//! A write-back an ended process left in flight, when the file can't be read at the next open, or
//! isn't there: whether the write got to the file is asked of the first look that reads it, so the
//! kit's own write is never taken for another program's save. Text and any file. The plant
//! `unread-write-given-up` (`MPC_BETA_PLANT`; the question dropped at that open, as it was) fails at
//! "is there once" and "nobody else". Crate-internal: the rows set the write-in-flight record
//! directly, as the kit does just before it writes the file.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::disk::hook::{self, Use};
use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::doc::Doc;
use crate::hash::file_hash;
use crate::store::{BlobReason, BlobSync, BlobVersion, DocKey, DocStore, SyncState, VersionReason};

struct H(AtomicU64);
impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    }
}

/// A host's place: the store, the clock, the root and the file in it. It outlives its managers, as
/// a store outlives the process that had it open.
struct Place {
    dir: PathBuf,
    ws: PathBuf,
    file: PathBuf,
    store: Arc<DocStore>,
    host: Arc<H>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn place(tag: &str, holds: &[u8]) -> Place {
    let name = format!("k2mb-unread-write-{tag}-{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let (ws, file) = (dir.join("ws"), dir.join("ws/a.md"));
    fs::write(&file, holds).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H(AtomicU64::new(1_000)));
    Place {
        dir,
        ws,
        file,
        store,
        host,
    }
}

fn agent() -> Participant {
    Participant::new("agent", "A", "#000", ParticipantKind::Agent, "cli")
}

impl Place {
    /// A process's manager.
    fn manager(&self) -> SessionManager {
        let h = self.host.clone();
        let blobs = BlobStore::open(
            self.store.clone(),
            self.dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || h.now_ms()),
        )
        .unwrap();
        SessionManager::new(self.store.clone(), self.host.clone(), Config::default())
            .with_blob_store(Arc::new(blobs))
    }

    fn id(&self) -> u64 {
        self.store.find(&key()).unwrap().unwrap()
    }

    /// The file out of its place, and what puts it back.
    fn away(&self) -> impl FnOnce() + '_ {
        let away = self.dir.join("away");
        fs::rename(&self.file, &away).unwrap();
        move || fs::rename(away, &self.file).unwrap()
    }
}

/// A text doc at "ab" whose write-back got to the file and was never noted: the process ended
/// between the two.
fn text_left_in_flight(tag: &str) -> Place {
    let p = place(tag, b"a\n");
    let mgr = p.manager();
    let s = mgr.open_file(Arc::new(MD), &key(), &p.file, &p.ws).unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "ab\n").unwrap();
    let bytes = s.read(c).unwrap().bytes;
    let live = Doc::from_store(MD.schema(), &p.store.load(p.id()).unwrap()).unwrap();
    let pending = SyncState {
        hash: file_hash(&p.store.doc_key(p.id(), crate::store::KIT).unwrap(), &bytes),
        seq: s.status().unwrap().version,
        state: live.encode_state().unwrap(),
    };
    p.store
        .set_pending_sync(p.id(), &pending, crate::store::KIT)
        .unwrap();
    fs::write(&p.file, &bytes).unwrap();
    // (dropped, not released: nothing is written back or noted)
    drop(s);
    drop(mgr);
    p
}

/// The same for an any-file doc at its version 2.
fn any_left_in_flight(tag: &str) -> Place {
    let p = place(tag, b"v1");
    let mgr = p.manager();
    let pack = Arc::new(AnyFile);
    let s = mgr.open_blob_file(pack, &key(), &p.file, &p.ws).unwrap();
    let info = mgr.blob_store().unwrap().put_bytes("ws", b"v2").unwrap();
    let (by, how) = ("agent", BlobReason::Write);
    let v = BlobVersion::new(info.id, info.size, 2_000, by, "A", "cli", how);
    p.store
        .commit_blob_versions(p.id(), "ws", 1, &[v], None)
        .unwrap();
    let pending = BlobSync {
        blob: info.id,
        stat: None,
    };
    p.store
        .set_blob_pending(p.id(), &pending, crate::store::KIT)
        .unwrap();
    fs::write(&p.file, b"v2").unwrap();
    drop(s);
    drop(mgr);
    p
}

/// The doc and the file after a look recognised the write: `want` (what was typed, once) in both, no
/// version of an outside save, and nothing left in flight.
fn assert_own_write(p: &Place, s: &Session, want: &str, how: &str) {
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.flush(c).unwrap();
    let versions = p.store.version_infos(p.id()).unwrap();
    let outside = versions
        .iter()
        .filter(|v| v.reason == VersionReason::External)
        .count();
    let text = s.read(c).unwrap().text_by_root.remove(0).1;
    eprintln!("{how}: text {text:?}, {outside} outside saves");
    assert_eq!(text, want, "what was typed is there once ({how})");
    assert_eq!(outside, 0, "the kit's own write is nobody else's ({how})");
    assert_eq!(fs::read(&p.file).unwrap(), want.as_bytes(), "in the file");
    assert_eq!(p.store.sync_states(p.id()).unwrap().1, None, "in flight");
}

/// Any failed read (EIO here, on every system), once or until a later open; with the doc at the
/// version in the file, or past it (a write-back the store couldn't note goes on in memory, and the
/// doc with it). Past it, the file's line taken for somebody's save would stand beside the doc's.
#[test]
fn a_text_write_is_recognised_after_a_failed_read() {
    for (how, fails, on) in [
        ("one read fails", 1, false),
        ("the open fails", 2, false),
        ("one read fails, the doc went on", 1, true),
        ("the open fails, the doc went on", 2, true),
    ] {
        let p = text_left_in_flight(&format!("text-{fails}-{on}"));
        if on {
            let mgr = p.manager();
            let s = mgr.open(Arc::new(MD), &key(), None).unwrap();
            let c = s.join(agent(), Stay::Held).unwrap().conn;
            s.replace_text(c, TextFilePack::ROOT, "abc\n").unwrap();
        }
        let mgr = p.manager();
        let open = || mgr.open_file(Arc::new(MD), &key(), &p.file, &p.ws);
        // the open itself gets in; the reads after it don't
        hook::fail(Use::Read, 1, fails, 5);
        let s = match (open(), fails) {
            (Ok(s), 1) => s,
            (Err(SessionError::Disk(_)), 2) => open().unwrap(),
            (r, _) => panic!("control: {how}: {:?}", r.map(|_| ())),
        };
        assert_eq!(hook::failures_left(), 0, "control: the reads failed");
        assert_own_write(&p, &s, if on { "abc\n" } else { "ab\n" }, how);
        drop(s);
        mgr.release().unwrap();
    }
}

/// A file that isn't there at that open and is back later (a network folder gone for a moment),
/// typed in meanwhile or not.
#[test]
fn a_text_write_is_recognised_when_its_file_is_back() {
    for (how, on) in [("the file is back", false), ("back after a change", true)] {
        let p = text_left_in_flight(&format!("text-away-{on}"));
        let back = p.away();
        let mgr = p.manager();
        let s = mgr.open_file(Arc::new(MD), &key(), &p.file, &p.ws).unwrap();
        assert_eq!(s.status().unwrap().disk, Some(DiskState::Missing));
        let c = s.join(agent(), Stay::Held).unwrap().conn;
        if on {
            s.replace_text(c, TextFilePack::ROOT, "abc\n").unwrap();
        }
        back();
        let look = s.file_changed().unwrap();
        eprintln!("{how}: {look:?}");
        assert_own_write(&p, &s, if on { "abc\n" } else { "ab\n" }, how);
        drop(s);
        mgr.release().unwrap();
    }
}

/// The versions of the any-file doc, and that nothing is left in flight.
fn reasons(p: &Place, s: &BlobSession, c: ConnId) -> Vec<BlobReason> {
    let flight = p.store.blob_sync_states(p.id()).unwrap().1;
    assert_eq!(flight, None, "nothing in flight");
    let versions = s.versions(c).unwrap();
    versions.into_iter().map(|(_, v)| v.reason).collect()
}

/// The same for an any-file doc that has a newer version by the time its file is back: no outside
/// save, no conflict copy, and the newer version is written.
#[test]
fn an_any_file_write_is_recognised_when_its_file_is_back() {
    let p = any_left_in_flight("any-away");
    let back = p.away();
    let mgr = p.manager();
    let pack = Arc::new(AnyFile);
    let s = mgr.open_blob_file(pack, &key(), &p.file, &p.ws).unwrap();
    assert_eq!(s.status().unwrap().disk, Some(DiskState::Missing));
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.write_bytes(c, b"v3", 2).unwrap();
    back();
    let look = s.file_changed().unwrap();
    s.flush(c).unwrap();
    let all = reasons(&p, &s, c);
    eprintln!("the file is back: {look:?}, versions {all:?}");
    let want = [BlobReason::Import, BlobReason::Write, BlobReason::Write];
    assert_eq!(all, want, "the kit's own write is nobody else's save");
    assert_eq!(fs::read(&p.file).unwrap(), b"v3", "the newer is written");
    assert_eq!(files_in(&p.ws), 1, "no conflict copy");
    drop(s);
    mgr.release().unwrap();
}

fn files_in(dir: &Path) -> usize {
    fs::read_dir(dir).unwrap().count()
}

/// The same when the first reads fail (EIO here, on every system): the open says so, and the next
/// one finds the kit's own write.
#[test]
fn an_any_file_write_is_recognised_after_a_failed_read() {
    let p = any_left_in_flight("any-unread");
    let mgr = p.manager();
    let open = || mgr.open_blob_file(Arc::new(AnyFile), &key(), &p.file, &p.ws);
    hook::fail(Use::Read, 1, 1, 5);
    let refused = open().map(|_| ());
    assert!(matches!(refused, Err(SessionError::Disk(_))), "{refused:?}");
    assert_eq!(hook::failures_left(), 0, "control: the read failed");
    let s = open().unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.flush(c).unwrap();
    assert_eq!(reasons(&p, &s, c).len(), 2, "no outside save");
    drop(s);
    mgr.release().unwrap();
}
