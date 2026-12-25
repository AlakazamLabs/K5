//! A save whose bytes can't be stored, where letting go of the stored carrier fails too (a full
//! disk fails both): the stored one is the file's from before the save, and nothing may take it
//! for the file's now, after the store is reopened or in another process.
//!
//! The blob put fails by [`DISK_FULL`]. The host hears of it (`AuditEvent::DiskError`) before the
//! session's next store write, and makes the store's next sync fail there
//! ([`PowerLoss::fail_next_sync`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::blob::{BlobConfig, BlobStore, DISK_FULL};
use crate::doc::Neutral;
use crate::schema::{Kind, Schema};
use crate::store::power_loss::PowerLoss;
use crate::store::{DocKey, DocStore, StoreSettings};

const ROOT: &str = "text";

/// A text file type that keeps a carrier: lines starting with `#` are opaque and first in the
/// file, the rest is the text.
struct Notes;

impl Notes {
    fn parts(b: &[u8]) -> (String, String) {
        let s = String::from_utf8_lossy(b).into_owned();
        let (opaque, text): (Vec<&str>, Vec<&str>) =
            s.split_inclusive('\n').partition(|l| l.starts_with('#'));
        (opaque.concat(), text.concat())
    }
}

impl Pack for Notes {
    fn schema(&self) -> Schema {
        Schema {
            name: "notes-carrier",
            roots: &[(ROOT, Kind::Text)],
        }
    }
    fn decode(&self, b: &[u8]) -> std::result::Result<PackContent, Declined> {
        Ok(PackContent {
            roots: vec![(ROOT.to_owned(), Neutral::Text(Self::parts(b).1))],
            codec: Vec::new(),
        })
    }
    fn encode(&self, c: &[(String, Neutral)], _: &[u8]) -> std::result::Result<Vec<u8>, PackError> {
        let text = c.first().and_then(|(_, n)| n.as_text());
        Ok(text.unwrap_or_default().as_bytes().to_vec())
    }
    fn wants_carrier(&self) -> bool {
        true
    }
    fn encode_from(
        &self,
        carrier: &[u8],
        c: &[(String, Neutral)],
        codec: &[u8],
    ) -> std::result::Result<Vec<u8>, PackError> {
        let opaque = Self::parts(carrier).0.into_bytes();
        Ok([opaque, self.encode(c, codec)?].concat())
    }
}

/// The host: at the disk error of a carrier's put, the store's next sync fails, while `armed`.
struct H {
    now: AtomicU64,
    layer: PowerLoss,
    armed: AtomicBool,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        let put =
            matches!(e, AuditEvent::DiskError { error, .. } if error.contains("(the carrier)"));
        if put && self.armed.swap(false, Ordering::SeqCst) {
            self.layer.fail_next_sync();
        }
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.notes".into(),
    }
}

/// The doc opened on the store image `image`, with its host, store and manager.
fn open(dir: &Path, image: Vec<u8>) -> (Arc<H>, Arc<DocStore>, SessionManager, Arc<Session>) {
    let layer = PowerLoss::from_image(image);
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
        layer: layer.clone(),
        armed: AtomicBool::new(false),
    });
    let path = dir.join("docs.redb");
    let store = DocStore::open_on_backend_for_tests(layer, path, StoreSettings::DEFAULT);
    let store = Arc::new(store.unwrap());
    let clock = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || clock.now_ms()),
    );
    let mgr = SessionManager::new(store.clone(), host.clone(), Config::default())
        .with_blob_store(Arc::new(blobs.unwrap()));
    let ws = dir.join("ws");
    let s = mgr.open_file(Arc::new(Notes), &key(), &ws.join("a.notes"), &ws);
    (host, store, mgr, s.unwrap())
}

fn join(s: &Session) -> ConnId {
    let p = Participant::new("p", "P", "#111111", ParticipantKind::Person, "cli");
    s.join(p, Stay::Held).unwrap().conn
}

/// Version `v`'s file, or the id of the refusal.
fn file_of(s: &Session, c: ConnId, v: u64) -> String {
    match s.file_at(c, v) {
        Ok(f) => String::from_utf8(f.bytes).unwrap(),
        Err(e) => e.report().id().to_owned(),
    }
}

/// A folder of the row's own, with an empty workspace in it.
fn folder(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("k2mb-unstored-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    fs::canonicalize(dir).unwrap()
}

/// An edit not written yet, a version named (2), then an outside save (3) of other opaque bytes
/// whose put fails, and so does the store's next write. The doc's folder and what `open` gave.
#[allow(clippy::type_complexity)]
fn both_fail(
    tag: &str,
) -> (
    PathBuf,
    (Arc<H>, Arc<DocStore>, SessionManager, Arc<Session>),
) {
    let dir = folder(tag);
    let file = dir.join("ws").join("a.notes");
    fs::write(&file, "# v1\na\n").unwrap();
    let (host, store, mgr, s) = open(&dir, Vec::new());
    let c = join(&s);
    s.replace_text(c, ROOT, "ab\n").unwrap();
    let named = s.name_version(c, "as it was", None).unwrap();
    assert_eq!(named, 2, "control");
    assert_eq!(file_of(&s, c, 2), "# v1\nab\n", "control: the named file");
    fs::write(&file, "# v2\na\n").unwrap();
    host.armed.store(true, Ordering::SeqCst);
    DISK_FULL.with(|d| d.set(true));
    let taken = s.file_changed();
    DISK_FULL.with(|d| d.set(false));
    assert!(taken.is_ok(), "control: the save is taken in: {taken:?}");
    // the write after the failed put has failed at the disk by now, or this one does
    let _ = s.name_version(c, "never stored", None);
    assert!(store.rollback_pending(), "control: a store write failed");
    (dir, (host, store, mgr, s))
}

/// The store is reopened at the next tick and the doc goes on: the write-back is made on the save's
/// bytes, held in memory, so the file keeps its opaque part; and the version named before the save
/// keeps its file.
#[test]
fn a_named_version_keeps_its_file_when_letting_go_fails_too() {
    let (dir, (_host, _store, mgr, s)) = both_fail("tick");
    mgr.tick().unwrap();
    let c = join(&s);
    s.flush(c).unwrap();
    let on_disk = fs::read_to_string(dir.join("ws").join("a.notes")).unwrap();
    assert_eq!(on_disk, "# v2\nab\n", "the file keeps its opaque part");
    assert_eq!(file_of(&s, c, 2), "# v1\nab\n", "the version named before");
    assert_eq!(file_of(&s, c, 3), "MPC-E208", "the save's version");
    assert_eq!(s.versions(c).unwrap().len(), 3, "and no other version");
    drop((s, mgr));
    let _ = fs::remove_dir_all(&dir);
}

/// The planted fault "stale stored carrier trusted": the row goes red at the version named before
/// the save.
#[test]
#[should_panic(expected = "the version named before")]
fn the_planted_stale_stored_carrier_trusted_is_caught() {
    use crate::differential::{with_keyed_mutant, KeyedMutant};
    let row = a_named_version_keeps_its_file_when_letting_go_fails_too;
    with_keyed_mutant(KeyedMutant::StaleStoredCarrierTrusted, row);
}

/// The process ends there instead: the next one finds a stored carrier that isn't the file's and
/// lets it go, and the file read gives the save's version its bytes.
#[test]
fn a_restart_after_letting_go_failed_repairs_the_saves_version() {
    let (dir, (host, _store, mgr, s)) = both_fail("restart");
    let image = host.layer.lose_power(0, true);
    drop((s, mgr));
    let (_host, _store, mgr, s) = open(&dir, image);
    let c = join(&s);
    assert_eq!(file_of(&s, c, 2), "# v1\nab\n", "the version named before");
    assert_eq!(file_of(&s, c, 3), "# v2\nab\n", "the save's version");
    s.flush(c).unwrap();
    let on_disk = fs::read_to_string(dir.join("ws").join("a.notes")).unwrap();
    assert_eq!(on_disk, "# v2\nab\n", "the file keeps its opaque part");
    assert_eq!(file_of(&s, c, 2), "# v1\nab\n", "after the write too");
    drop((s, mgr));
    let _ = fs::remove_dir_all(&dir);
}

/// The save's own record fails at the disk after the session moved its sync point: nothing of the
/// save is kept, and after the reopening it is taken in whole, once, with its own bytes.
#[test]
fn a_save_whose_record_fails_is_taken_in_whole_after_the_reopening() {
    let dir = folder("record");
    let file = dir.join("ws").join("a.notes");
    fs::write(&file, "# v1\na\n").unwrap();
    let (host, store, mgr, s) = open(&dir, Vec::new());
    let c = join(&s);
    s.replace_text(c, ROOT, "ab\n").unwrap();
    s.name_version(c, "as it was", None).unwrap();
    // the save holds the edit too, so the sync point moves to the doc's version
    fs::write(&file, "# v2\nab\n").unwrap();
    host.layer.fail_next_sync();
    let taken = s.file_changed();
    assert!(taken.is_err(), "control: its record fails: {taken:?}");
    assert!(store.rollback_pending(), "control: at the disk");
    mgr.tick().unwrap();
    s.check_disk().unwrap();
    let c = join(&s);
    let all = s.versions(c).unwrap();
    let files: Vec<String> = all.iter().map(|v| file_of(&s, c, v.id)).collect();
    assert_eq!(
        files,
        ["# v1\na\n", "# v1\nab\n", "# v2\nab\n"],
        "each its own"
    );
    s.flush(c).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "# v2\nab\n", "the file");
    drop((s, mgr));
    let _ = fs::remove_dir_all(&dir);
}
