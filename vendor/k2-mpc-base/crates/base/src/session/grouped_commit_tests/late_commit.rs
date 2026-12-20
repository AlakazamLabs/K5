//! A call that took its doc before a commit failed at the disk, and commits after the store's
//! reopen (`store/group.rs`, the rollback epoch): the doc's check at its lock is behind it, so
//! the store refuses the write itself (`MPC-E526`), whichever thread makes it, and nothing of
//! the call reaches the store.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

use super::*;
use crate::store::power_loss::PowerLoss;
use crate::store::{steps, Step, WriteAs};

/// What another thread does while a call holds the doc, run by the call's own first write as it
/// begins (the test step `Checked`): `layer` fails the flush of the change that waits for the
/// disk, and the store is reopened at its durable state. `at` gets the store's commits then.
fn fail_and_reopen_at_the_first_write(
    store: &Arc<DocStore>,
    layer: &PowerLoss,
    at: &Arc<AtomicU64>,
) {
    let (store, layer, at) = (store.clone(), layer.clone(), at.clone());
    steps::at(Step::Checked, move || {
        layer.fail_next_sync();
        assert!(
            store.flush().is_err(),
            "control: the flush failed at the disk"
        );
        assert!(
            store.rollback_pending(),
            "control: the store waits for its reopen"
        );
        store.reopen_in_place().unwrap();
        at.store(store.commits(), SeqCst);
    });
}

/// The store `layer` holds on disk, opened afresh after a flush: what a later open reads.
fn on_disk(
    store: &Arc<DocStore>,
    layer: &PowerLoss,
    d: &Path,
    settings: StoreSettings,
) -> Arc<DocStore> {
    store.flush().unwrap();
    let image = layer.lose_power(0, true);
    Arc::new(
        DocStore::open_on_backend_for_tests(
            PowerLoss::from_image(image),
            d.join("docs.redb"),
            settings,
        )
        .unwrap(),
    )
}

/// A text doc's call (an edit) that took the doc before the failure and commits after the reopen,
/// on the doc `opts` makes: refused `MPC-E526` by the store, and the store opened afresh from what
/// the disk holds then has the doc's durable change only. Plant: `commit-skips-epoch` (the store
/// takes a doc's write at any epoch) caught at the refusal.
fn a_late_text_commit(arm: &str, opts: &OpenOptions) {
    let d = dir(arm);
    let layer = PowerLoss::default();
    let h = host(1_000_000);
    let settings = grouped_as(1024, 10_000);
    let store = Arc::new(
        DocStore::open_on_backend_for_tests(layer.clone(), d.join("docs.redb"), settings).unwrap(),
    );
    let m = manager(&store, &h);
    let k = key("late.md");
    let (s, c) = make_one(&m, &store, &k, opts);
    assert!(
        append(&s, c, "kept").durable,
        "control: {arm}: the first change is durable"
    );
    assert!(
        !append(&s, c, "lost").durable,
        "control: {arm}: the second change waits for the disk"
    );
    let at = Arc::new(AtomicU64::new(0));
    fail_and_reopen_at_the_first_write(&store, &layer, &at);
    let late = try_append(&s, c, "late");
    assert!(
        steps::ran(),
        "control: {arm}: the call reached its first write"
    );
    let shown = late
        .as_ref()
        .map(|r| r.version)
        .map_err(|e| e.report().id().to_owned());
    println!(
        "LATE-COMMIT-ROW {arm}: the call's commit after the reopen: {shown:?}; commits {} at the reopen, {} after",
        at.load(SeqCst),
        store.commits()
    );
    assert!(
        late.as_ref().is_err_and(|e| e.report().id() == "MPC-E526"),
        "row: {arm}: the late commit of the text doc is refused MPC-E526: {shown:?}"
    );
    let _ = m.release();
    drop((s, m));
    let fresh = on_disk(&store, &layer, &d, settings);
    let m = manager(&fresh, &h);
    let s = m
        .open(Arc::new(MD), &k, None)
        .unwrap_or_else(|e| panic!("row: {arm}: the store loads the doc: {e}"));
    let c = s
        .join(
            Participant::new("bob", "Bob", "#654321", ParticipantKind::Person, "tab"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    assert_eq!(
        s.read(c).unwrap().text_by_root[0].1,
        "start\nkept\n",
        "row: {arm}: nothing of the late call is in the store"
    );
    m.release().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// [`a_late_text_commit`] on a Yrs doc.
#[test]
fn a_late_text_commit_is_refused_yrs() {
    a_late_text_commit("late-yrs", &OpenOptions::new());
}

/// [`a_late_text_commit`] on a native doc.
#[cfg(feature = "native")]
#[test]
fn a_late_text_commit_is_refused_native() {
    a_late_text_commit("late-native", &OpenOptions::new().engine(DocEngine::Native));
}

/// An any-file doc's call (a version's name) that took the doc before the failure and commits
/// after the reopen: refused `MPC-E526` by the store, and the store opened afresh from what the
/// disk holds has no name on the version. Plant: `anyfile-commit-skips-epoch` (an any-file doc's
/// writes are the kit's, at any epoch) caught at the refusal.
#[test]
fn a_late_anyfile_commit_is_refused() {
    let d = dir("late-anyfile");
    let h = host(1_000_000);
    let settings = grouped_as(1024, 10_000);
    let layer = PowerLoss::default();
    let store = Arc::new(
        DocStore::open_on_backend_for_tests(layer.clone(), d.join("docs.redb"), settings).unwrap(),
    );
    let m = blob_manager(&d, &store, &h);
    let k = key("late.idx");
    let mut bytes = IDX.as_bytes();
    let s = m.open_blob(ix_pack(), &k, Some(&mut bytes)).unwrap();
    let ann = blob_join(&s, "ann", ParticipantKind::Person);
    store.flush().unwrap();
    let v0 = s.status().unwrap().version;
    let kept = IDX.replace("wall|-", "wall|k");
    let v1 = s.write_bytes(ann, kept.as_bytes(), v0).unwrap().version;
    let lost = IDX.replace("wall|-", "wall|l");
    s.write_bytes(ann, lost.as_bytes(), v1).unwrap();
    assert!(
        store.durable_through() < store.commits(),
        "control: the second write waits for the disk"
    );
    let at = Arc::new(AtomicU64::new(0));
    fail_and_reopen_at_the_first_write(&store, &layer, &at);
    let late = s.name_version(ann, v1, "late");
    assert!(steps::ran(), "control: the call reached its first write");
    let shown = late.as_ref().map_err(|e| e.report().id().to_owned());
    println!(
        "LATE-COMMIT-ROW anyfile: the name's commit after the reopen: {shown:?}; commits {} at the reopen, {} after",
        at.load(SeqCst),
        store.commits()
    );
    assert!(
        late.as_ref().is_err_and(|e| e.report().id() == "MPC-E526"),
        "row: the late commit of the any-file doc is refused MPC-E526: {shown:?}"
    );
    let _ = m.release();
    drop((s, m));
    let fresh = on_disk(&store, &layer, &d, settings);
    let id = fresh.find(&k).unwrap().expect("the doc is in the store");
    let named: Vec<_> = fresh
        .blob_versions(id)
        .unwrap()
        .into_iter()
        .filter_map(|(v, b)| b.name.map(|n| (v, n)))
        .collect();
    assert!(
        !named.iter().any(|(_, n)| n == "late"),
        "row: nothing of the late call is in the store: {named:?}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A doc's late write made from another thread than the one whose call took the doc: the store
/// write a session makes, called directly with the epoch the doc was loaded at, after a commit
/// failed at the disk and the store was reopened. Refused, and nothing written; the same write at
/// the store's epoch lands (the control). Plant: `commit-skips-epoch` caught at the refusal.
#[test]
fn a_late_write_from_another_thread_is_refused() {
    let d = dir("late-thread");
    let layer = PowerLoss::default();
    let h = host(1_000_000);
    let settings = grouped_as(1024, 10_000);
    let store = Arc::new(
        DocStore::open_on_backend_for_tests(layer.clone(), d.join("docs.redb"), settings).unwrap(),
    );
    let m = manager(&store, &h);
    let k = key("thread.md");
    // the doc's epoch: read before its load, as its session reads it
    let loaded_at = store.rollback_epoch();
    let (s, c) = make_one(&m, &store, &k, &OpenOptions::new());
    let id = store.find(&k).unwrap().expect("the doc is in the store");
    assert!(
        append(&s, c, "kept").durable,
        "control: the first change is durable"
    );
    assert!(
        !append(&s, c, "lost").durable,
        "control: the second change waits for the disk"
    );
    layer.fail_next_sync();
    assert!(
        store.flush().is_err(),
        "control: the flush failed at the disk"
    );
    store.reopen_in_place().unwrap();
    assert_ne!(
        store.rollback_epoch(),
        loaded_at,
        "control: the epoch moved on"
    );
    let before = store.commits();
    let other = store.clone();
    let late =
        std::thread::spawn(move || other.set_client_as(id, 7_007, "late", WriteAs::Doc(loaded_at)))
            .join()
            .unwrap();
    println!(
        "LATE-COMMIT-ROW thread: the write at the doc's old epoch: {late:?}; commits {before} before, {} after",
        store.commits()
    );
    assert!(
        matches!(late, Err(crate::store::StoreError::Recovering)),
        "row: the late write from another thread is refused: {late:?}"
    );
    assert_eq!(
        store.client_owner(id, 7_007).unwrap(),
        None,
        "row: nothing of the late write is in the store"
    );
    let now = store.rollback_epoch();
    let other = store.clone();
    let landed =
        std::thread::spawn(move || other.set_client_as(id, 7_008, "now", WriteAs::Doc(now)))
            .join()
            .unwrap();
    assert!(
        landed.is_ok(),
        "control: the same write at the store's epoch lands: {landed:?}"
    );
    assert_eq!(
        store.client_owner(id, 7_008).unwrap().as_deref(),
        Some("now"),
        "control: the write at the store's epoch is in the store"
    );
    let _ = m.release();
    drop((s, m));
    let _ = std::fs::remove_dir_all(&d);
}
