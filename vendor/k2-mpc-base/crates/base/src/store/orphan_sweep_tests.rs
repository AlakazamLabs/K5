//! Which rows an open's sweep removes ([`super::sweep_orphans`]): what an older kit's delete left
//! of a doc, and nothing of a doc whose own row was lost to damage.
//!
//! The plant `sweep-takes-lost-docs` (`MPC_BETA_PLANT`; the sweep as it was: every id with no doc
//! is a deleted one) is caught at its row, alone in the plants part (`tools/tests/full.sh`).
//! `tools/n1/n1.sh node-deleted` runs the two rows below that a previous release writes between.

use super::ownerless_tests::rows_everywhere;
use super::tests::{key, meta, TmpDir};
use super::*;
use crate::blob::BlobId;

/// The per-doc tables that aren't swept, each with the release that added it. An older kit leaves
/// a deleted doc's rows in a table it doesn't know, so each must be known to every kit that opens
/// a store holding it: the oldest for a store of format 5 is v0.9.0, of format 6 v0.10.0, of
/// format 8 v0.19.0, and of format 8 with the native bit v0.20.0 (v0.19.0 refuses the bit).
const NOT_SWEPT: &[(&str, &str)] = &[
    ("docs", "v0.1.0"),
    ("snapshots", "v0.1.0"),
    ("updates", "v0.1.0"),
    ("clients", "v0.1.0"),
    ("versions", "v0.1.0"),
    ("approvals", "v0.1.0"),
    ("sync", "v0.1.0"),
    ("changes", "v0.1.0"),
    ("reverts", "v0.1.0"),
    ("revert_index", "v0.1.0"),
    ("revert_carry", "v0.1.0"),
    ("revert_stats", "v0.1.0"),
    ("blob_versions", "v0.1.0"),
    ("blob_sync", "v0.1.0"),
    ("doc_keys", "v0.2.0"),
    ("change_clocks", "v0.3.0"),
    ("blob_approvals", "v0.5.0"),
    ("provenance", "v0.9.0, with format 5"),
    ("elem_writes", "v0.10.0, with format 6"),
    ("row_marks", "v0.10.0, with format 6"),
    ("overwrite_notes", "v0.10.0, with format 6"),
    ("doc_chunk_keys", "v0.19.0, with format 8"),
    ("doc_chunks", "v0.19.0, with format 8"),
    ("doc_manifests", "v0.19.0, with format 8"),
    ("doc_segments", "v0.19.0, with format 8"),
    ("doc_removals", "v0.19.0, with format 8"),
    ("native_records", "v0.20.0, with the native bit"),
    ("native_gens", "v0.20.0, with the native bit"),
];

/// Whether an open sweeps `table`.
fn swept(table: &str) -> bool {
    ADDITIVE_TABLES.iter().any(|t| t.rows.name() == table)
}

/// Every per-doc table is swept or known to every kit that opens a store holding it
/// ([`NOT_SWEPT`]). A table added later fails here until it is on one list; without a new format
/// it belongs on the sweep's, or a doc an older kit deletes keeps its rows there, and everything
/// else the sweep would have removed with them.
#[test]
fn a_table_an_older_kit_doesnt_know_is_swept() {
    let mut off: Vec<&str> = DOC_TABLES.iter().map(|(t, _)| t.name()).collect();
    off.retain(|t| !swept(t));
    off.sort_unstable();
    let mut listed: Vec<&str> = NOT_SWEPT.iter().map(|(t, _)| *t).collect();
    listed.sort_unstable();
    assert_eq!(off, listed);
}

/// The per-doc tables holding a row of doc `id` in the closed store at `path`, and whether the
/// path index has it.
fn held(path: &Path, id: DocId) -> (Vec<&'static str>, bool) {
    let db = Database::open(path).unwrap();
    let r = db.begin_read().unwrap();
    let there: Vec<String> = r
        .list_tables()
        .unwrap()
        .map(|t| redb::TableHandle::name(&t).to_owned())
        .collect();
    let tables = DOC_TABLES.iter().map(|(t, _)| t);
    let tables = tables.filter(|t| there.iter().any(|n| n == t.name()));
    let tables = tables.filter(|t| t.holds(&r, id).unwrap());
    let paths = r.open_table(PATHS).unwrap();
    let mut paths = paths.iter().unwrap();
    (
        tables.map(|t| t.name()).collect(),
        paths.any(|kv| kv.unwrap().1.value() == id),
    )
}

/// A closed store with three docs, `deleted.md`, `lost.md` and `kept.md`, each with a row in every
/// per-doc table `pick` takes. Their values name one blob, which holds a reference for each.
fn three_everywhere(path: &Path, pick: impl Fn(&str) -> bool) -> [DocId; 3] {
    let s = DocStore::open(path).unwrap();
    let ids = ["deleted.md", "lost.md", "kept.md"].map(|p| s.create(&meta(p)).unwrap());
    let no = s
        .blob_space_or_create("ws-1", [1; 32], crate::store::KIT)
        .unwrap()
        .no;
    let blob = BlobId::from_slice(&[3; 32]).unwrap();
    let w = s.begin_write(crate::store::KIT).unwrap();
    for id in ids {
        let pick = |t: &str| t != "docs" && pick(t);
        rows_everywhere(&w, id, &[blob], (no, blob), pick);
    }
    // (a version's and a value's, of each doc)
    let row = super::blob::enc_row(&super::blob::BlobRow {
        size: 1,
        refs: 6,
        since_ms: 1,
    });
    w.open_table(super::blob::BLOBS)
        .unwrap()
        .insert((no, blob.as_bytes().as_slice()), row.as_slice())
        .unwrap();
    w.commit().unwrap();
    ids
}

/// Doc `id`'s own row goes from the closed store at `path`, as damage would take it.
fn lose(path: &Path, id: DocId) {
    let db = Database::open(path).unwrap();
    let w = db.begin_write().unwrap();
    assert!(w.open_table(DOCS).unwrap().remove(id).unwrap().is_some());
    w.commit().unwrap();
}

/// This build's open of the closed store at `path`, whose doc `deleted` an older kit deleted and
/// whose doc `lost` lost its own row: nothing is left under the first (erasure wins), and not a
/// row of the second, or of `kept`, goes; the lost one alone is listed, in every table it has.
fn open_sweeps_the_deleted_alone(path: &Path, [deleted, lost, kept]: [DocId; 3]) {
    let before = [lost, kept].map(|id| held(path, id));
    let s = DocStore::open(path).unwrap();
    let listed = s.ownerless_rows().unwrap();
    drop(s);
    assert_eq!(
        held(path, deleted),
        (vec![], false),
        "row: nothing is left of the deleted doc"
    );
    assert_eq!(
        held(path, lost),
        before[0],
        "row: every row of the lost doc is kept"
    );
    assert_eq!(held(path, kept), before[1], "row: the other doc's rows");
    let listed: Vec<_> = listed
        .into_iter()
        .map(|o| (o.id, o.key, o.tables))
        .collect();
    assert_eq!(
        listed,
        [(lost, Some(key("lost.md")), before[0].0.clone())],
        "row: the lost doc alone is listed, in every table"
    );
}

/// An open after an older kit's delete, the oldest one's (it knows no table but [`NOT_SWEPT`]'s), and
/// after the loss of another doc's own row: the deleted doc's rows go from every table on the
/// sweep's list, and the lost doc keeps all of its. The blob both name keeps the lost one's
/// references. `sweep-takes-lost-docs` fails at the lost doc's rows.
#[test]
fn an_open_sweeps_a_deleted_doc_and_keeps_a_lost_one() {
    let d = TmpDir::new("sweep-lost");
    let native = |t: &str| t.starts_with("native_");
    let ids = three_everywhere(&d.db(), |t| !native(t));
    {
        let db = Database::open(d.db()).unwrap();
        let w = db.begin_write().unwrap();
        let known = |t: &str| NOT_SWEPT.iter().any(|(n, _)| *n == t);
        for (t, _) in DOC_TABLES.iter().filter(|(t, _)| known(t.name())) {
            t.erase(&w, ids[0]).unwrap();
        }
        w.open_table(PATHS)
            .unwrap()
            .remove(key("deleted.md").index().as_str())
            .unwrap();
        w.commit().unwrap();
    }
    let left = held(&d.db(), ids[0]).0;
    assert_eq!(
        left.len(),
        DOC_TABLES.len() - NOT_SWEPT.len(),
        "control: {left:?}"
    );
    lose(&d.db(), ids[1]);
    open_sweeps_the_deleted_alone(&d.db(), ids);
    let s = DocStore::open(d.db()).unwrap();
    let no = s.blob_space("ws-1").unwrap().unwrap().no;
    let blob = BlobId::from_slice(&[3; 32]).unwrap();
    // (the older kit's delete gives a version's back; the copy of it above doesn't)
    let refs = s.blob_row(no, &blob).unwrap().unwrap().refs;
    assert_eq!(refs, 5, "row: the deleted doc's value alone let go");
}

/// What the store a previous release of `level` opens may hold: 5, 6 and 8 are store formats, 9
/// is 8 with the native bit.
fn level_of(table: &str) -> u64 {
    match NOT_SWEPT.iter().find(|(t, _)| *t == table) {
        Some((_, since)) if since.ends_with("format 6") => 6,
        Some((_, since)) if since.ends_with("format 8") => 8,
        Some((_, since)) if since.ends_with("native bit") => 9,
        _ => 5,
    }
}

fn n1_dir() -> std::path::PathBuf {
    std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT").into()
}

/// The store of the N−1 check of a delete (`tools/n1/n1.sh node-deleted`): three docs with a row in
/// every per-doc table this build has, as far as the previous release opens a store holding them
/// (`K2MB_N1_LEVEL`, [`level_of`]).
#[test]
#[ignore = "run by name: tools/n1/n1.sh node-deleted"]
fn n1_deleted_producer() {
    let path = n1_dir().join("docs.redb");
    let level: u64 = std::env::var("K2MB_N1_LEVEL").unwrap().parse().unwrap();
    let ids = three_everywhere(&path, |t| level_of(t) <= level);
    let db = Database::open(&path).unwrap();
    let w = db.begin_write().unwrap();
    {
        let mut m = w.open_table(META).unwrap();
        m.insert("store_format", level.min(8)).unwrap();
        if level >= 8 {
            let native = if level == 9 { FEATURE_NATIVE } else { 0 };
            m.insert(features::REQUIRED_FEATURES, FEATURE_CHUNKED | native)
                .unwrap();
        }
    }
    w.commit().unwrap();
    drop(db);
    let rows = held(&path, ids[0]).0;
    println!(
        "N-1 DELETED level {level}: each doc in {} tables",
        rows.len()
    );
    assert!(rows.len() > ADDITIVE_TABLES.len(), "{rows:?}");
}

/// The store [`n1_deleted_producer`] wrote, after the previous release deleted `deleted.md`:
/// what that left is in swept tables alone (none, for a release that knows every table:
/// `N1_PREV_KNOWS_ALL=1`), and this build's open removes it, while `lost.md`, whose own row goes
/// first, keeps every row.
#[test]
#[ignore = "run by name: tools/n1/n1.sh node-deleted"]
fn n1_deleted_after() {
    let path = n1_dir().join("docs.redb");
    let ids = [1, 2, 3];
    let (left, in_paths) = held(&path, ids[0]);
    println!("N-1 DELETED the previous release left {left:?}");
    assert!(!in_paths, "row: the previous release deleted the doc");
    let knows_all = std::env::var("N1_PREV_KNOWS_ALL").as_deref() == Ok("1");
    assert_eq!(left.is_empty(), knows_all, "control: {left:?}");
    assert!(left.iter().all(|t| swept(t)), "row: all swept: {left:?}");
    lose(&path, ids[1]);
    open_sweeps_the_deleted_alone(&path, ids);
    println!("N-1 DELETED nothing left of doc 1; the lost doc's rows kept and listed");
}
