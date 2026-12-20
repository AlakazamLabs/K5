//! Rows of `ownerless.rs`, in every build: the listing and the removal of what is under an id no
//! doc has. (Engine records under one, and the listing of a native doc: `native_sweep_tests.rs`;
//! the blobs' and segments' files: `session/manager_tests.rs`.)
//!
//! Plants (`MPC_BETA_PLANT`), one per run, each caught at the `row:` assert its row names, alone
//! in the plants part (`tools/tests/full.sh`): `erase-skips-a-table`, `ownerless-path-kept`,
//! `ownerless-next-id-too`, `ownerless-spaces-unsearched`, `ownerless-doc-unchecked`.

use std::sync::{Arc, Mutex};

use super::blob::{enc_row, enc_version, BlobRow, BLOBS, BLOB_VERSIONS};
use super::seq_floor::{floor_in, set_floor_in, Space};
use super::tests::{key, meta, plant_row, TmpDir};
use super::*;
use crate::blob::BlobId;
use crate::session::{AuditEvent, Config, Host, Participant, Rights, SessionError, SessionManager};

const NOW: u64 = 9_000;

#[derive(Default)]
struct H(Mutex<Vec<AuditEvent>>);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        NOW
    }
    fn on_event(&self, ev: &AuditEvent) {
        self.0.lock().unwrap().push(ev.clone());
    }
}

/// Whether [`rows_everywhere`] writes to `table` in this build: without the native engine, engine
/// records are refused, so they have a row of their own.
fn planted_here(table: &str) -> bool {
    table != "docs" && (cfg!(feature = "native") || !table.starts_with("native_"))
}

/// The bytes of a version of blob `b`.
fn version_of(b: &BlobId) -> Vec<u8> {
    enc_version(&BlobVersion {
        blob: *b,
        size: 1,
        mtime_ms: None,
        at_ms: 1,
        author: "p".into(),
        author_name: "P".into(),
        via: "cli".into(),
        on_behalf_of: None,
        reason: BlobReason::Write,
        name: None,
        restored_from: None,
        conflict_copy: None,
        redacted: false,
        turn: None,
        verb: None,
        calls: Vec::new(),
        revert: None,
    })
}

/// A row of doc `id` in every table of [`DOC_TABLES`] `pick` takes but its own (`docs`): each
/// valid where a delete, a sweep or an open reads it. Its versions hold `versions`, from version 7
/// on, and its values name `named`, of space `no`.
pub(super) fn rows_everywhere(
    w: &redb::WriteTransaction,
    id: DocId,
    versions: &[BlobId],
    (no, named): (u64, BlobId),
    pick: impl Fn(&str) -> bool,
) {
    for (t, _) in DOC_TABLES.iter().filter(|(t, _)| pick(t.name())) {
        match t.name() {
            "blob_versions" => {
                let mut t = w.open_table(BLOB_VERSIONS).unwrap();
                for (n, b) in (7..).zip(versions) {
                    t.insert((id, n), version_of(b).as_slice()).unwrap();
                }
            }
            "doc_blob_refs" => {
                let mut t = w.open_table(blob_refs::DOC_BLOB_REFS).unwrap();
                let row = blob_refs::enc_ref(no);
                t.insert((id, named.to_hex().as_str()), row.as_slice())
                    .unwrap();
            }
            // (with `authored`, which the opens of some releases read beside it)
            "reverts" => {
                let rec = RevertRecord {
                    author: "p".into(),
                    on_behalf_of: None,
                    at_ms: 1,
                    roots: Vec::new(),
                    elems: Vec::new(),
                };
                let mut t = w.open_table(history::REVERTS).unwrap();
                t.insert((id, 7), history::enc_record(&rec).unwrap().as_slice())
                    .unwrap();
            }
            "authored" => {
                let mut t = w.open_table(history::AUTHORED).unwrap();
                t.insert((id, 7), history::enc_authored(&[]).as_slice())
                    .unwrap();
            }
            // this build's version of the row, which doesn't decode: damage, not a newer kit's
            "native_gens" => {
                let mut t = w.open_table(super::native::NATIVE_GENS).unwrap();
                t.insert(id, [4u8].as_slice()).unwrap();
            }
            _ => plant_row(w, *t, id),
        }
    }
}

/// A doc whose own row is lost, with a row in every per-doc table, its path entry there or gone
/// too, beside a doc with the next id and the same rows. The lost one alone is listed, with its
/// key while the path index has it and every table; the removal leaves nothing under its id (nor
/// its path, version floor or nonce) and everything of the next doc's, releases its blob
/// references as a delete does (a blob the next doc uses keeps that one's), is on the disk when it
/// returns under grouped saves too, and raises one event of counts.
/// `erase-skips-a-table` and `ownerless-path-kept` fail at "nothing is left",
/// `ownerless-next-id-too` at the next doc's rows, `ownerless-spaces-unsearched` at the
/// references.
#[test]
fn every_row_of_a_lost_doc_goes_and_none_of_the_next_ones() {
    for path_kept in [true, false] {
        let what = format!("path kept: {path_kept}");
        let d = TmpDir::new(&format!("ownerless-{path_kept}"));
        let grouped = StoreSettings::DEFAULT
            .with_commit_durability(CommitDurability::grouped(1_024, 10_000).unwrap());
        let s = Arc::new(DocStore::open_with(d.db(), grouped).unwrap());
        let lost = s.create(&meta("lost.md")).unwrap();
        let next = s.create(&meta("next.md")).unwrap();
        assert_eq!(next, lost + 1, "control: the next id");
        // (another space's number comes first, and has none of the blobs)
        s.blob_space_or_create("another", [2; 32], crate::store::KIT)
            .unwrap();
        let no = s
            .blob_space_or_create("ws-1", [1; 32], crate::store::KIT)
            .unwrap()
            .no;
        let [shared, own, named] = [1u8, 2, 3].map(|n| BlobId::from_slice(&[n; 32]).unwrap());
        let w = s.begin_write(crate::store::KIT).unwrap();
        rows_everywhere(&w, lost, &[shared, own], (no, named), planted_here);
        rows_everywhere(&w, next, &[shared], (no, named), planted_here);
        for (b, refs) in [(shared, 2), (own, 1), (named, 2)] {
            let row = enc_row(&BlobRow {
                size: 1,
                refs,
                since_ms: 1,
            });
            let mut t = w.open_table(BLOBS).unwrap();
            t.insert((no, b.as_bytes().as_slice()), row.as_slice())
                .unwrap();
        }
        for id in [lost, next] {
            set_floor_in(&w, Space::Text, id, 50).unwrap();
            let mut n = w.open_table(super::native::NATIVE_NONCES).unwrap();
            n.insert([id as u8; 16].as_slice(), id).unwrap();
        }
        w.commit().unwrap();
        assert_eq!(s.ownerless_rows().unwrap(), [], "row: {what}: none yet");
        let kept = s.tables_holding(next).unwrap();
        s.lose_doc_for_tests(lost, !path_kept);

        let tables: Vec<&str> = DOC_TABLES
            .iter()
            .map(|(t, _)| t.name())
            .filter(|t| planted_here(t))
            .collect();
        let listed = s.ownerless_rows().unwrap();
        assert_eq!(listed.len(), 1, "row: {what}: the lost doc alone");
        let o = &listed[0];
        let want = path_kept.then(|| key("lost.md"));
        assert_eq!(
            (o.id, &o.key, &o.tables, o.newer),
            (lost, &want, &tables, false),
            "row: {what}: the lost doc, in every table"
        );
        let host = Arc::new(H::default());
        let m = SessionManager::new(s.clone(), host.clone(), Config::default());
        let gone = m.remove_ownerless_rows(lost).unwrap();
        assert_eq!(
            s.durable_through(),
            s.commits(),
            "row: {what}: on the disk when the call returns"
        );
        assert_eq!(
            s.tables_holding(lost).unwrap(),
            Vec::<&str>::new(),
            "row: {what}: nothing is left under its id"
        );
        assert_eq!(
            s.tables_holding(next).unwrap(),
            kept,
            "row: {what}: every row of the next doc's stays"
        );
        let refs = [shared, own, named].map(|b| s.blob_row(no, &b).unwrap().unwrap().refs);
        assert_eq!(refs, [1, 0, 1], "row: {what}: its blob references went");
        let since = s.blob_row(no, &own).unwrap().unwrap().since_ms;
        assert_eq!(since, NOW, "row: {what}: the grace starts now");
        let w = s.begin_write(crate::store::KIT).unwrap();
        let floors = [lost, next].map(|id| floor_in(&w, Space::Text, id).unwrap());
        assert_eq!(floors, [0, 50], "row: {what}: the version floors");
        let owners: Vec<DocId> = {
            let t = w.open_table(super::native::NATIVE_NONCES).unwrap();
            let rows = redb::ReadableTable::iter(&t).unwrap();
            rows.map(|kv| kv.unwrap().1.value()).collect()
        };
        assert_eq!(owners, [next], "row: {what}: the nonces");
        drop(w);
        // one row per table, and one more version
        let rows = tables.len() as u64 + 1;
        assert_eq!((gone.id, &gone.key, gone.rows), (lost, &want, rows));
        assert!(gone.bytes > 0);
        let told = AuditEvent::OwnerlessRowsRemoved {
            id: lost,
            key: gone.key.clone(),
            rows,
            bytes: gone.bytes,
        };
        assert_eq!(*host.0.lock().unwrap(), [told], "row: {what}: one event");
        assert_eq!(s.ownerless_rows().unwrap(), [], "row: {what}: none left");
        s.create(&meta("lost.md"))
            .expect("row: its path is free again");
        m.release().unwrap();
    }
}

/// The removal is refused, nothing written and no event, for an id a doc has (named), for one
/// nothing is under, and, in a build without the native engine, for one with engine records, which
/// it can't tell from a newer version's.
/// `ownerless-doc-unchecked` fails at the refusal that names the doc.
#[test]
fn an_id_the_listing_doesnt_name_is_refused() {
    let d = TmpDir::new("ownerless-refused");
    let s = Arc::new(DocStore::open(d.db()).unwrap());
    let a = s.create(&meta("a.md")).unwrap();
    let w = s.begin_write(crate::store::KIT).unwrap();
    plant_row(&w, DocRows::Pair(UPDATES), a);
    #[cfg(not(feature = "native"))]
    plant_row(&w, DocRows::Clock(super::native::NATIVE_RECORDS), 900);
    w.commit().unwrap();
    let commits = s.commits();
    let host = Arc::new(H::default());
    let m = SessionManager::new(s.clone(), host.clone(), Config::default());
    for (id, says) in [
        (a, "ws-1/a.md: delete the doc instead"),
        (12_345, "no rows are under id 12345"),
        #[cfg(not(feature = "native"))]
        (900, "holds engine records"),
    ] {
        let e = m.remove_ownerless_rows(id).unwrap_err();
        let SessionError::BadEdit(why) = &e else {
            panic!("row: {id}: refused: {e:?}");
        };
        assert!(why.contains(says), "row: {id}: it says why: {why}");
        assert_eq!(e.report().id(), "MPC-E113", "row: {id}");
    }
    assert_eq!(s.commits(), commits, "row: nothing was committed");
    assert!(host.0.lock().unwrap().is_empty(), "row: no event");
    m.release().unwrap();
}
