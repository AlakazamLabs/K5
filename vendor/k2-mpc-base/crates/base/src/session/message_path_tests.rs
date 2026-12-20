//! A path in a message that leaves the kit (an error, an audit event, the wire) is the file's
//! path inside its root, or `<outside>/` and a name: never a folder above the root, which may be
//! a person's name, with a space in it or not. Each row's root is under such a folder. The plant
//! `message-path-whole` (`MPC_BETA_PLANT`; the path whole, as it was) fails at "a folder above
//! the root".

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::store::{CommitInterrupt, DocKey, DocStore, INTERRUPT_COMMIT};

/// The clock, and what each `DiskError` event said.
struct H {
    now: AtomicU64,
    said: Mutex<Vec<String>>,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        if let AuditEvent::DiskError { error, .. } = e {
            self.said.lock().unwrap().push(error.clone());
        }
    }
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
/// The folders above the root, which no message may name.
const ABOVE: [&str; 3] = ["k2mb-message-path", "Ann Example", "her space"];
/// The file in the root, spaces and all.
const FILE: &str = "some notes/a b.md";

struct Fx {
    dir: PathBuf,
    ws: PathBuf,
    path: PathBuf,
    host: Arc<H>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: FILE.into(),
    }
}

fn fx(tag: &str) -> Fx {
    let name = format!("{}-{tag}-{}", ABOVE[0], std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&dir);
    let ws = dir.join(ABOVE[1]).join(ABOVE[2]);
    let path = ws.join(FILE);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"one\n").unwrap();
    let (ws, path) = (
        fs::canonicalize(&ws).unwrap(),
        fs::canonicalize(&path).unwrap(),
    );
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
        said: Mutex::new(Vec::new()),
    });
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let clock = Arc::new(move || h.now_ms());
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        clock,
    )
    .unwrap();
    let mgr = SessionManager::new(store, host.clone(), Config::default());
    Fx {
        dir,
        ws,
        path,
        host,
        mgr: mgr.with_blob_store(Arc::new(blobs)),
    }
}

impl Fx {
    /// The tick's errors, a minute on.
    fn tick(&self) -> Vec<String> {
        self.host.now.fetch_add(60_000, Ordering::SeqCst);
        let rep = self.mgr.tick().unwrap();
        rep.errors.iter().map(|(_, e)| e.to_string()).collect()
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut *self.host.said.lock().unwrap())
    }
}

fn own() -> Participant {
    Participant::new("own", "Own", "#123456", ParticipantKind::Person, "tab")
}

/// Every text of `texts` (at least one) names the file by its path in the root and no folder
/// above it.
fn safe(texts: &[String], what: &str) {
    assert!(!texts.is_empty(), "control: {what}: something was said");
    for t in texts {
        for a in ABOVE {
            assert!(
                !t.contains(a),
                "row: {what}: a folder above the root is named: {t}"
            );
        }
        // (on Windows these rows hold the file, and an error for that has a sentence of its own,
        // with no path in it)
        let held = cfg!(windows) && *t == SessionError::FileInUse.to_string();
        assert!(
            held || t.contains(FILE),
            "row: {what}: the file is named: {t}"
        );
    }
}

/// The file at `p` there, and no reader can open it, until this is dropped.
#[cfg(unix)]
struct Unreadable(PathBuf);

#[cfg(unix)]
impl Unreadable {
    fn new(p: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(p, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(fs::File::open(p).is_err(), "control: it can't be opened");
        Self(p.to_owned())
    }
}

#[cfg(unix)]
impl Drop for Unreadable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o644));
    }
}

/// The file at `p` there, and no reader can open it, until this is dropped: this handle shares it
/// with nobody.
#[cfg(windows)]
struct Unreadable(#[allow(dead_code)] fs::File);

#[cfg(windows)]
impl Unreadable {
    fn new(p: &Path) -> Self {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::File::options().read(true).share_mode(0).open(p);
        let held = held.unwrap();
        assert!(fs::File::open(p).is_err(), "control: it can't be opened");
        Self(held)
    }
}

/// A live doc whose file can't be read: the tick's report, the host's event and the call's own
/// error.
#[test]
fn a_live_docs_disk_error_names_its_file_in_the_root() {
    let f = fx("live");
    let s = f
        .mgr
        .open_file(Arc::new(MD), &key(), &f.path, &f.ws)
        .unwrap();
    let _c = s.join(own(), Stay::Held).unwrap();
    fs::write(&f.path, b"saved outside, and longer\n").unwrap();
    let _u = Unreadable::new(&f.path);
    safe(&f.tick(), "live: the tick's report");
    safe(&f.said(), "live: the event");
    let e = s.file_changed().unwrap_err();
    safe(&[e.to_string()], "live: the call");
}

/// The same for an any-file doc, and promoting it.
#[test]
fn an_any_file_docs_disk_error_names_its_file_in_the_root() {
    let f = fx("blob");
    let s = f
        .mgr
        .open_blob_file(Arc::new(AnyFile), &key(), &f.path, &f.ws)
        .unwrap();
    let _c = s.join(own(), Stay::Held).unwrap();
    fs::write(&f.path, b"saved outside, and longer\n").unwrap();
    let _u = Unreadable::new(&f.path);
    safe(&f.tick(), "any file: the tick's report");
    safe(&f.said(), "any file: the event");
    let e = s.file_changed().unwrap_err();
    safe(&[e.to_string()], "any file: the call");
    let e = f.mgr.promote_blob(Arc::new(MD), &key()).err();
    let e = e.expect("control: the promotion needs the file");
    safe(&[e.to_string()], "any file: a promotion");
}

/// An any-file doc whose outside save couldn't be recorded, and then can't be read again: the
/// next write is refused for it.
#[test]
fn a_write_refused_for_an_unrecorded_save_names_its_file_in_the_root() {
    let f = fx("unrecorded");
    let s = f
        .mgr
        .open_blob_file(Arc::new(AnyFile), &key(), &f.path, &f.ws)
        .unwrap();
    let c = s.join(own(), Stay::Held).unwrap().conn;
    let v = s.status().unwrap().version;
    fs::write(&f.path, b"saved outside, and longer\n").unwrap();
    INTERRUPT_COMMIT.with(|i| i.set(Some(CommitInterrupt::Before)));
    let refused = s.file_changed();
    INTERRUPT_COMMIT.with(|i| i.set(None));
    assert!(refused.is_err(), "control: the save isn't recorded");
    safe(&f.said(), "unrecorded: the event");
    let _u = Unreadable::new(&f.path);
    let e = s.write_bytes(c, b"mine\n", v).unwrap_err();
    safe(&[e.to_string()], "unrecorded: the next write");
}
