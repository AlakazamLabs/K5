//! A native doc's person keeps one writer across sessions on one store (feature `native`):
//! a join with no host device key takes the store as its device (`store/incarnation.rs`), and
//! a store that was copied, restored, left open or rewritten without its re-record rotates, so
//! it never continues a writer's line from an older point.
//!
//! - One writer over many sessions (a stateless join at once; a stateful one after a clean
//!   release, or after the park when its end was unclean); the Yrs twin as before.
//! - Rotation (the engine's detection above a peer's S is in `engine/native.rs`): a copy, an
//!   unclean close, a missing incarnation and a rewrite stopped after its swap each rotate,
//!   and the next edit is under a writer the doc never held; a clean close, and a clean rewrite,
//!   keep it.
//! - Reuse only under the store's lock: a second opener is refused before anything is read.
//! - Printed rows (ignored, run by name): growth per session, fresh against reused, on an
//!   uncut store and on a cut one.
//!
//! The three rows of record run at both writer caps (`Config::writers_max`, set by [`config_at`]):
//! at cap 0 as above; at cap 1, where the person writes under the doc's one shared writer
//! (`live/shared.rs`) and owns none, the writer a row follows is that shared writer
//! ([`Open::session`] returns it): one over every session and a clean close, a new one the doc
//! never held after each rotation, and no writer of the person's own.
//!
//! Plants (`MPC_BETA_PLANT`), one per run: `no-rotation-on-restore`, caught at the rotation row's
//! copy cell; `store-file-no-identity` (the store file read with no identity, as on Windows before
//! the kit read file ids there), caught at its cell of another file put at the store's path.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::{ClientId, Edit, MAX_KIT_CLIENT};
use crate::store::{DocKey, DocStore, Rotation, StoreError};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const ROOT: &str = TextFilePack::ROOT;

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

/// The host's keys, from the doc's [`crate::NativeDocId`] alone (its store's salt and id), so
/// a copy of the store opens under the same keys, as a host's key service gives them.
struct Keys;

impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &str| {
            let mut m = b"host master".to_vec();
            m.extend_from_slice(label.as_bytes());
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at("digest"), at("secret")))
    }
}

fn config(reuse: bool) -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        reuse_person_writers: reuse,
        ..Config::default()
    }
}

/// [`config`] with reuse on, at writers cap `cap`, set here and never read from the environment.
fn config_at(cap: usize) -> Config {
    Config {
        writers_max: cap,
        ..config(true)
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    }
}

fn person() -> Participant {
    Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "tab")
}

fn dir(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "k2mb-wreuse-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A store opened at `path` and its manager, at the config's writers cap.
struct Open {
    store: Arc<DocStore>,
    mgr: SessionManager,
    cap: usize,
}

fn open_at(path: &Path, host: &Arc<H>, c: Config) -> Open {
    let store = Arc::new(DocStore::open(path).unwrap());
    let cap = c.writers_max;
    let mgr = SessionManager::new(store.clone(), host.clone(), c).with_native_keys(Arc::new(Keys));
    Open { store, mgr, cap }
}

impl Open {
    /// Every session released and the store dropped by its last holder: a clean close, or
    /// with `abrupt` none (the incarnation's open mark stays set).
    fn close(self, abrupt: bool) {
        self.mgr.release().unwrap();
        drop(self.mgr);
        let store = Arc::try_unwrap(self.store)
            .ok()
            .expect("the test holds the store's last reference");
        if abrupt {
            store.drop_unclean_for_tests();
        } else {
            drop(store);
        }
    }

    /// One session: the doc opened (made, native or not, the first time), the person joined
    /// (stateless: [`Session::join_shared`]; or stateful, its end a release or a leave), one
    /// edit, the end, the doc closed. Returns the writer the edit went in under: the one the join
    /// took, or at cap 1 the doc's shared writer (the join's client is then its handle).
    fn session(&self, native: bool, stateless: bool, release: bool) -> ClientId {
        let k = key();
        let s = match self.store.find(&k).unwrap() {
            Some(_) => self.mgr.open(Arc::new(MD), &k, None).unwrap(),
            None => {
                let opts = if native {
                    OpenOptions::new().engine(DocEngine::Native)
                } else {
                    OpenOptions::new()
                };
                self.mgr
                    .open_with(Arc::new(MD), &k, Some(b"x\n"), &opts)
                    .unwrap()
            }
        };
        let j = if stateless {
            s.join_shared(person(), Stay::Held).unwrap()
        } else {
            s.join(person(), Stay::Held).unwrap()
        };
        s.edit(
            j.conn,
            vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![Hunk {
                    start: 0,
                    end: 0,
                    insert: "y".into(),
                }],
            }],
            None,
        )
        .unwrap();
        // at cap 1 (or past another cap) the doc's shared writer
        let writer = match self.cap == 1 || j.shared_writer {
            false => j.client,
            true => {
                let w = s.shared_writer_for_tests().unwrap();
                assert!(
                    j.shared_writer && w.is_some_and(|w| w != j.client),
                    "control: cap {}: the edit went in under the doc's shared writer: {w:?}",
                    self.cap
                );
                w.unwrap()
            }
        };
        if release {
            s.release(j.conn).unwrap();
        } else {
            s.leave(j.conn).unwrap();
        }
        drop(s);
        // the session ends: the doc is closed (the manager stays, as a host's does)
        self.mgr.close(&key(), "session end").unwrap();
        assert!(
            (2..=MAX_KIT_CLIENT).contains(&writer),
            "row: a writer in 2..=2^53-2 (never 0, never the import's): {writer}"
        );
        writer
    }

    /// The writers the doc holds: every writer with an owner row in the store (each one that
    /// made a change), with its owner; the import's writer among them.
    fn owners(&self) -> Vec<(ClientId, String)> {
        let id = self.store.find(&key()).unwrap().expect("the doc is stored");
        let mut w = self.store.clients_of(id).unwrap();
        w.sort_unstable();
        w
    }

    /// The person's writers the doc holds ([`Open::owners`] of the person's pid).
    fn writers(&self) -> Vec<ClientId> {
        self.owners()
            .into_iter()
            .filter(|(_, pid)| pid == "ann")
            .map(|(c, _)| c)
            .collect()
    }
}

/// A native doc's person keeps one writer over 100 stateless sessions on one store, and
/// across a clean close and reopen of the store. A stateful join (a tab) takes it too after a
/// clean release; after an unclean end (a leave) it is parked, so the next stateful join takes
/// a fresh writer, and once the park is over the parked writer is let again. The Yrs twin
/// takes a fresh writer per session, as before (no device key). At cap 1 every session writes
/// under the doc's one shared writer: the same over all of them and a clean reopen, a parked tab
/// costs no writer, the person owns none, and the Yrs twin's sessions share one writer too.
#[test]
fn a_native_docs_person_keeps_one_writer_across_sessions() {
    for cap in [0, 1] {
        across_sessions(cap);
    }
}

fn across_sessions(cap: usize) {
    let d = dir("r1");
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let path = d.join("docs.redb");
    let o = open_at(&path, &host, config_at(cap));
    let first = o.session(true, true, false);
    let mut same = 1;
    for _ in 1..100 {
        assert_eq!(
            o.session(true, true, false),
            first,
            "row: cap {cap}: a stateless session takes the person's one writer"
        );
        same += 1;
    }
    assert_eq!(same, 100, "control: cap {cap}: 100 sessions");
    o.close(false);
    let o = open_at(&path, &host, config_at(cap));
    assert_eq!(
        o.store.incarnation().map(|i| i.rotation),
        Some(Rotation::Kept),
        "control: cap {cap}: a clean close keeps the incarnation"
    );
    assert_eq!(
        o.session(true, true, false),
        first,
        "row: cap {cap}: the same writer after a clean close and reopen"
    );
    assert_eq!(
        o.session(true, false, true),
        first,
        "row: cap {cap}: a stateful join takes it, then releases it cleanly"
    );
    assert_eq!(
        o.session(true, false, false),
        first,
        "row: cap {cap}: a stateful join takes it again (its end now unclean: parked)"
    );
    let fresh = o.session(true, false, true);
    if cap == 0 {
        assert_ne!(
            fresh, first,
            "row: a parked writer isn't let within the park"
        );
    } else {
        // what the park holds is the tab's handle, never a writer
        assert_eq!(
            fresh, first,
            "row: cap {cap}: a parked tab costs no writer: the next writes under the shared one"
        );
    }
    host.now
        .fetch_add(config_at(cap).person_writer_park_ms + 1, Ordering::SeqCst);
    let after = o.session(true, false, true);
    assert!(
        after == first || after == fresh,
        "row: cap {cap}: after the park a known writer is let again, not a new one: {after}"
    );
    if cap == 0 {
        assert_eq!(
            o.writers().len(),
            2,
            "row: the person's two writers in the doc after 105 sessions (the parked one and the \
             one drawn while it was parked): {:?}",
            o.owners()
        );
    } else {
        assert!(
            o.writers().is_empty() && !o.owners().iter().any(|(c, _)| *c == first),
            "row: cap {cap}: after 105 sessions the person owns no writer, and nobody the shared \
             one: {:?}",
            o.owners()
        );
    }
    o.close(false);
    // the Yrs twin: no device key, a fresh writer per session
    let d2 = dir("r1-yrs");
    let o = open_at(&d2.join("docs.redb"), &host, config_at(cap));
    let mut seen: Vec<ClientId> = (0..5).map(|_| o.session(false, true, false)).collect();
    seen.sort_unstable();
    seen.dedup();
    if cap == 0 {
        assert_eq!(
            seen.len(),
            5,
            "row: Yrs, a fresh writer per session, as before"
        );
    } else {
        assert!(
            seen.len() == 1 && o.writers().is_empty(),
            "row: cap {cap}: Yrs, one shared writer for every session, none of the person's: \
             {seen:?}, {:?}",
            o.owners()
        );
    }
    o.close(false);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&d2);
}

/// Rotation is the guarantee (below a peer's S nothing detects a re-emitted change; above it,
/// the engine does: `engine/native.rs`). Each cell writes a native doc under the person's writer `t` on a
/// store, does something to the store, reopens it, and makes the next edit: kept, it is `t`
/// again; rotated, it is a writer the doc never held, so no `(t, seq)` is written again.
/// Cells: a clean close (kept), a clean rewrite (kept: the kit's own new file), a copy opened
/// as another file (rotated), another file put at the store's path (rotated: only the file's
/// identity tells it from the store), an unclean close (rotated), the incarnation's rows removed
/// (rotated), a rewrite stopped between its swap and its re-record, then an abrupt stop (rotated,
/// as an unclean close), and a file recorded with no identity (rotated, once: the open after
/// that keeps the new epoch).
/// `MPC_BETA_PLANT=no-rotation-on-restore` fails at the copy cell, and
/// `MPC_BETA_PLANT=store-file-no-identity` at the cell of another file at the store's path (on
/// Windows that was a kit's behaviour while it read no file ids there). At cap 1 `t` is the doc's shared
/// writer, and the writers the doc held are every writer of its changes, owned or not.
#[test]
fn a_copied_or_restored_store_rotates_its_writers() {
    for cap in [0, 1] {
        rotation(cap);
    }
}

fn rotation(cap: usize) {
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let mut cells = 0;
    for (what, want) in [
        ("a clean close", Rotation::Kept),
        ("a clean rewrite", Rotation::Kept),
        ("a copy opened as another file", Rotation::OtherFile),
        ("another file put at the store's path", Rotation::OtherFile),
        ("an unclean close", Rotation::Unclean),
        ("the incarnation's rows removed", Rotation::Missing),
        ("a rewrite stopped after its swap", Rotation::Unclean),
        ("a file recorded with no identity", Rotation::OtherFile),
    ] {
        let at = format!("cap {cap}: {what}");
        let d = dir("r2");
        let path = d.join("docs.redb");
        let o = open_at(&path, &host, config_at(cap));
        let t = o.session(true, true, false);
        let mut reopen = path.clone();
        match what {
            "a clean close" => o.close(false),
            "a clean rewrite" => {
                o.store.rewrite_file().unwrap();
                o.close(false);
            }
            "a copy opened as another file" => {
                o.close(false);
                reopen = d.join("copy.redb");
                std::fs::copy(&path, &reopen).unwrap();
            }
            // a copy renamed over the store's path, the store kept aside (so no file id is
            // reused): the same path, another file
            "another file put at the store's path" => {
                o.close(false);
                let other = d.join("other.redb");
                std::fs::copy(&path, &other).unwrap();
                std::fs::rename(&path, d.join("old.redb")).unwrap();
                std::fs::rename(&other, &path).unwrap();
            }
            "an unclean close" => o.close(true),
            // as a kit that knew no file ids on Windows recorded it
            "a file recorded with no identity" => {
                o.close(false);
                let db = redb::Database::open(&path).unwrap();
                let w = db.begin_write().unwrap();
                {
                    let mut meta = w
                        .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
                        .unwrap();
                    meta.insert("writer_file_dev", 0).unwrap();
                    meta.insert("writer_file_ino", 0).unwrap();
                }
                w.commit().unwrap();
            }
            "the incarnation's rows removed" => {
                o.close(false);
                let db = redb::Database::open(&path).unwrap();
                let w = db.begin_write().unwrap();
                {
                    let mut meta = w
                        .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
                        .unwrap();
                    meta.remove("writer_epoch_lo").unwrap();
                    meta.remove("writer_epoch_hi").unwrap();
                }
                w.commit().unwrap();
            }
            _ => {
                crate::store::REWRITE_INTERRUPT.with(|c| c.set(true));
                let r = o.store.rewrite_file();
                assert!(r.is_err(), "control: {at}: the rewrite stopped: {r:?}");
                o.close(true);
            }
        }
        let o = open_at(&reopen, &host, config_at(cap));
        assert_eq!(
            o.store.incarnation().map(|i| i.rotation),
            Some(want),
            "row: {at}: the open's incarnation"
        );
        let mut held: Vec<ClientId> = o.owners().into_iter().map(|(c, _)| c).collect();
        if cap == 1 {
            // nobody owns the shared writer: every writer of the doc's changes
            let id = o.store.find(&key()).unwrap().expect("the doc is stored");
            let rows = o.store.clock_rows_for_tests(id).unwrap();
            held.extend(rows.into_iter().map(|r| r.0));
            assert!(held.contains(&t), "control: {at}: the doc held {t}");
        }
        let next = o.session(true, true, false);
        if want == Rotation::Kept {
            assert_eq!(next, t, "row: {at}: the same writer");
        } else {
            assert_ne!(next, t, "row: {at}: never the writer of the older line");
            assert!(
                !held.contains(&next),
                "row: {at}: a writer the doc never held, so no (writer, seq) it held is \
                 written again: {next} among {held:?}"
            );
        }
        o.close(false);
        if what == "a file recorded with no identity" {
            let o = open_at(&reopen, &host, config_at(cap));
            assert_eq!(
                o.store.incarnation().map(|i| i.rotation),
                Some(Rotation::Kept),
                "row: {at}: once: the next open keeps the epoch"
            );
            o.close(false);
        }
        let _ = std::fs::remove_dir_all(&d);
        cells += 1;
    }
    assert_eq!(cells, 8, "control: cap {cap}: every cell ran");
    println!("WRITER-ROTATION cap={cap} cells={cells}");
}

/// Reuse only under the store's lock (`MPC-E505`): a second opener of a store is refused
/// before it reads or writes anything, so two opens can never write under one writer at once;
/// the first opener's incarnation and its writer are untouched. At cap 1 the writer is the doc's
/// shared one, untouched too.
#[test]
fn writer_reuse_holds_only_under_the_store_lock() {
    for cap in [0, 1] {
        let d = dir("r3");
        let host = Arc::new(H {
            now: AtomicU64::new(1_000_000),
        });
        let path = d.join("docs.redb");
        let o = open_at(&path, &host, config_at(cap));
        let t = o.session(true, true, false);
        let inc = o.store.incarnation();
        let second = DocStore::open(&path);
        assert!(
            matches!(second, Err(StoreError::Locked)),
            "row: cap {cap}: a second opener is refused typed: {:?}",
            second.err()
        );
        assert_eq!(
            o.store.incarnation(),
            inc,
            "row: cap {cap}: the incarnation untouched"
        );
        assert_eq!(
            o.session(true, true, false),
            t,
            "row: cap {cap}: the writer untouched"
        );
        o.close(false);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Printed, not of record (run by name, release): a native doc opened over N sessions by one
/// person, each one edit, fresh writers (reuse off) against reused: the writers the doc holds,
/// the store file's bytes and the time of the doc's load after the last session.
#[test]
#[ignore = "a measurement: tools/perf/measure.sh runs it (release, on a node); the measures part once, small: tools/tests/full.sh"]
fn writer_growth_per_session() {
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let sizes = [100usize, 1_000, 10_000];
    for &n in &sizes[..if crate::differential::small() { 1 } else { 3 }] {
        for reuse in [false, true] {
            let d = dir("growth");
            let path = d.join("docs.redb");
            let o = open_at(&path, &host, config(reuse));
            for _ in 0..n {
                o.session(true, true, false);
            }
            let writers = o.writers().len();
            // the doc's load: every writer it holds comes with it
            let t = std::time::Instant::now();
            let s = o.mgr.open(Arc::new(MD), &key(), None).unwrap();
            let open_ms = t.elapsed().as_millis();
            drop(s);
            o.mgr.close(&key(), "measured").unwrap();
            o.close(false);
            let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            println!(
                "WRITER-GROWTH sessions={n} arm={} writers={writers} store_bytes={bytes} \
                 open_ms={open_ms}",
                if reuse { "reused" } else { "fresh" }
            );
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// Printed, not of record (run by name, release): [`writer_growth_per_session`] on a cut store.
/// One person opens the native doc over N sessions (100, 1,000, 10,000), each five edits, then
/// a host tick with the host idle (the cut queue cuts the doc when its cadence says), then the
/// doc's close; fresh writers (reuse off) against reused. Printed per arm: the writers the doc
/// holds, the store file's bytes, the generation the store holds (its base, its records, the
/// changes since its cut), the time of the doc's load after the last session, and the engine's
/// heap figure for the loaded doc (`Meter::heap_bytes`: the engine's own count of its heap,
/// the per-writer state included; the kit exposes no finer resident accounting).
#[test]
#[ignore = "a measurement: tools/perf/measure.sh runs it (release, on a node); the measures part once, small: tools/tests/full.sh"]
fn writer_growth_per_session_cut() {
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let sizes = [100usize, 1_000, 10_000];
    for &n in &sizes[..if crate::differential::small() { 1 } else { 3 }] {
        for reuse in [false, true] {
            let d = dir("growth-cut");
            let path = d.join("docs.redb");
            let o = open_at(&path, &host, config(reuse));
            let k = key();
            let mut cuts = 0;
            for _ in 0..n {
                let s = match o.store.find(&k).unwrap() {
                    Some(_) => o.mgr.open(Arc::new(MD), &k, None).unwrap(),
                    None => o
                        .mgr
                        .open_with(
                            Arc::new(MD),
                            &k,
                            Some(b"x\n"),
                            &OpenOptions::new().engine(DocEngine::Native),
                        )
                        .unwrap(),
                };
                let j = s.join_shared(person(), Stay::Held).unwrap();
                for _ in 0..5 {
                    s.edit(
                        j.conn,
                        vec![Edit::Text {
                            root: ROOT.into(),
                            hunks: vec![Hunk {
                                start: 0,
                                end: 0,
                                insert: "y".into(),
                            }],
                        }],
                        None,
                    )
                    .unwrap();
                }
                s.leave(j.conn).unwrap();
                drop(s);
                // the host idle, then its tick: the queue cuts the doc when it is due
                host.now.fetch_add(2_000, Ordering::SeqCst);
                cuts += o.mgr.tick().unwrap().native_cuts.len();
                o.mgr.close(&k, "session end").unwrap();
            }
            let writers = o.writers().len();
            let t = std::time::Instant::now();
            let s = o.mgr.open(Arc::new(MD), &k, None).unwrap();
            let open_ms = t.elapsed().as_millis();
            let heap = s.native_heap_for_tests().unwrap().unwrap_or(0);
            let (g, total, since) = s
                .native_cut_state_for_tests()
                .unwrap()
                .expect("a native doc its store holds");
            drop(s);
            o.mgr.close(&k, "measured").unwrap();
            o.close(false);
            let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            println!(
                "WRITER-GROWTH-CUT sessions={n} arm={} writers={writers} cuts={cuts} \
                 changes={total} gen={} base={} records={} since={since} store_bytes={bytes} \
                 open_ms={open_ms} engine_heap_bytes={heap}",
                if reuse { "reused" } else { "fresh" },
                g.gen,
                g.base,
                g.count
            );
            assert!(g.base > 0, "control: the store was cut");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}
