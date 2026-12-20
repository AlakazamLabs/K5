//! N−1 of the two paths on which an earlier release rewrites the store file by itself (tools/n1/n1.sh
//! `layout-open-sweep` and `layout-blob-purge`), built against `<dir>/old`, that release as hosts
//! ship it. `<dir>` is a store this repo's `n1_open_paths_producer` wrote (`tests/n1_open_paths.rs`):
//! `a.md` (a live doc), `b.bin` (an any-file doc), `v.idx` (a file type's doc with a verb log) and a
//! doc set aside, with the files it names beside it. Its `expect.txt` says what this release must
//! do:
//!
//! - `open`: open the store. With `open-sweep` the open finds a stale verb log, removes it and
//!   rewrites the file: the file is new after it (its inode) and holds no byte of the log. With
//!   `blob-purge` it purges a version of `b.bin`, which commits the rewrite's mark and then rewrites
//!   the file: the purge reports the rewrite done and the file is new. Either way it reads every
//!   doc (`a.md`'s text and named versions, the heads of `b.bin` and `v.idx`), edits `a.md`
//!   (`a-prev.txt`), and opens the store again and reads them again.
//! - `refuse BITS`: refuse the store at open by the required features `BITS`, before it changes
//!   anything: the file's bytes are the same after.
//!
//! `<dir> <open-sweep|blob-purge> <variant>`; its last line is `N1-CHECKED opened=N read=N
//! refused=N`.
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::errors::Refusal;
use k2_mpc_base::session::{
    AnyFile, AuditEvent, BlobSession, Config, ConnId, Host, NotReached, Participant,
    ParticipantKind, Rights, Session, SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore, StoreError};

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
/// The verb log's argument (the producer's `STALE`).
const STALE: &[u8] = b"zq90STALELOGk3";

static NOW: AtomicU64 = AtomicU64::new(1_960_000_000_000);

struct H;

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        NOW.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn key(p: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: p.into(),
    }
}

fn file(dir: &Path, f: &str) -> String {
    fs::read_to_string(dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"))
}

fn num(dir: &Path, f: &str) -> u64 {
    let t = file(dir, f);
    t.trim().parse().unwrap_or_else(|e| panic!("{f}: {e}"))
}

fn held(db: &Path, what: &[u8]) -> bool {
    fs::read(db).unwrap().windows(what.len()).any(|w| w == what)
}

fn ino(db: &Path) -> u64 {
    fs::metadata(db).unwrap().ino()
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

fn head_bytes(s: &BlobSession, c: ConnId) -> Vec<u8> {
    let v = s.status().unwrap().version;
    let mut r = s.read_version(c, v).unwrap();
    let mut out = Vec::new();
    r.reader.read_to_end(&mut out).unwrap();
    out
}

/// The store at `dir` on this release, refused at open by the required features `bits` (a number,
/// or `unwired`: the producer's switch hook named none), its file unchanged.
fn refuses(dir: &Path, bits: &str) {
    let db = dir.join("docs.redb");
    let before = fs::read(&db).unwrap();
    let got = DocStore::open(&db);
    let same = fs::read(&db).unwrap() == before;
    let e = match got {
        Ok(_) => panic!(
            "row: the previous release opened a store it must refuse at open by a required \
             feature ({bits}); the file unchanged: {same}"
        ),
        Err(e) => e,
    };
    match (bits, &e) {
        ("unwired", e) => panic!(
            "row: the store this build wrote with the stored-history switch on must be refused \
             at open by the switch's required feature; the hook is not wired, and this release \
             said {e:?} ({e}); the file unchanged: {same}"
        ),
        (b, StoreError::UnknownFeatures { unknown, .. }) => {
            let want: u64 = b.parse().unwrap_or_else(|_| panic!("expect.txt: bits {b}"));
            assert_eq!(*unknown, want, "row: the features it names ({e})");
        }
        (_, e) => panic!("row: refused at open by a required feature, not {e:?} ({e})"),
    }
    assert_eq!(e.report().id(), "MPC-E502", "row: its code ({e})");
    assert!(same, "row: the refused store's file is unchanged");
    println!("N-1 OPEN PATHS refused at open: MPC-E502: {e}");
    println!("N1-CHECKED opened=0 read=0 refused=1");
}

/// A host's manager on `dir`'s store, opened by this release, and the store.
fn manager(dir: &Path, what: &str) -> (Arc<DocStore>, SessionManager) {
    let db = dir.join("docs.redb");
    let store = match DocStore::open(&db) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            let again = DocStore::open(&db).map(drop);
            panic!(
                "row: the previous release opens the store ({what}): {e:?} ({e}); opened \
                 again: {again:?}"
            )
        }
    };
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(|| NOW.load(Ordering::SeqCst)),
    );
    let blobs = Arc::new(blobs.unwrap());
    // the release's Config is non-exhaustive: set its fields one by one
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    let m = SessionManager::new(store.clone(), Arc::new(H), c).with_blob_store(blobs);
    (store, m)
}

/// Every doc read as it must be: `a.md` as `now` (and its named versions), and the heads of
/// `b.bin` and `v.idx`. How many reads were held to what they must be.
fn reads(dir: &Path, m: &SessionManager, now: &str) -> u64 {
    let s = m.open(Arc::new(MD), &key("a.md"), None);
    let s = s.unwrap_or_else(|e| panic!("row: the previous release opens a.md: {e:?}"));
    let c = s.join(person("own"), Stay::Held).unwrap().conn;
    assert_eq!(text(&s, c), file(dir, now), "row: a.md as {now}");
    let all = s.versions(c).unwrap();
    for (name, f) in [("the first", "a-first.txt"), ("the second", "a-second.txt")] {
        let v = all.iter().find(|v| v.name.as_deref() == Some(name));
        let v = v.unwrap_or_else(|| panic!("row: a.md's version {name:?}"));
        assert_eq!(s.show(c, v.id).unwrap()[0].1, file(dir, f), "row: {name}");
    }
    for (doc, head) in [("b.bin", "b-head.bytes"), ("v.idx", "v-head.bytes")] {
        let b = m.open_blob(Arc::new(AnyFile), &key(doc), None);
        let b = b.unwrap_or_else(|e| panic!("row: the previous release opens {doc}: {e:?}"));
        let c = b.join(person("own"), Stay::Held).unwrap().conn;
        let want = fs::read(dir.join(head)).unwrap();
        assert_eq!(head_bytes(&b, c), want, "row: {doc}'s head");
    }
    println!("N-1 OPEN PATHS read: a.md as {now}, its two named versions, b.bin's and v.idx's heads");
    4
}

/// The store at `dir` on this release, which must open it and take the path `sweep` names.
fn opens(dir: &Path, sweep: bool) {
    let db = dir.join("docs.redb");
    let what = if sweep { "open-sweep" } else { "blob-purge" };
    let at = ino(&db);
    if sweep {
        assert!(held(&db, STALE), "control: the stale verb log is in the file");
    }
    let (store, m) = manager(dir, what);
    if sweep {
        assert_ne!(ino(&db), at, "row: the open's sweep rewrote the file");
        assert!(!held(&db, STALE), "row: no byte of the swept verb log is in the file");
        println!("N-1 OPEN PATHS the open swept the stale verb log and rewrote the file");
    }
    let mut read = reads(dir, &m, "a.txt");
    let s = m.open(Arc::new(MD), &key("a.md"), None).unwrap();
    let c = s.join(person("own"), Stay::Held).unwrap().conn;
    let now = format!("{}the previous release's line\n", text(&s, c));
    s.replace_text(c, ROOT, &now)
        .unwrap_or_else(|e| panic!("row: the previous release edits a.md: {e:?}"));
    fs::write(dir.join("a-prev.txt"), &now).unwrap();
    drop(s);
    if !sweep {
        let b = m.open_blob(Arc::new(AnyFile), &key("b.bin"), None).unwrap();
        let c = b.join(person("own"), Stay::Held).unwrap().conn;
        let gone = num(dir, "b-purge.txt");
        let at = ino(&db);
        let out = b.purge(c, Some(gone));
        let out = out.unwrap_or_else(|e| panic!("row: the previous release purges {gone}: {e:?}"));
        let left = out.not_reached.iter().filter(|n| matches!(n, NotReached::StoreFile));
        assert!(
            out.rewrite.is_some() && left.count() == 0,
            "row: the purge rewrote the store file: {:?}",
            out.not_reached
        );
        assert_ne!(ino(&db), at, "row: a new file after the purge's rewrite");
        assert!(b.read_version(c, gone).is_err(), "row: the purged version reads no more");
        println!("N-1 OPEN PATHS b.bin's version {gone} purged, the store file rewritten");
        read += 1;
    }
    m.release().unwrap();
    drop(m);
    let one = Arc::try_unwrap(store).is_ok();
    assert!(one, "control: nothing holds the store once its manager is released");
    // again, after what it did: the mark its rewrite cleared holds no open shut
    let (_store, m) = manager(dir, &format!("again, after its {what}"));
    read += reads(dir, &m, "a-prev.txt");
    m.release().unwrap();
    println!("N-1 OPEN PATHS the previous release opened the store twice ({what})");
    println!("N1-CHECKED opened=2 read={read} refused=0");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, what, variant] = &args[..] else {
        panic!("usage: <dir> <open-sweep|blob-purge> <variant>");
    };
    let dir = Path::new(dir);
    let expect = file(dir, "expect.txt");
    println!("N-1 OPEN PATHS the previous release, {what}, variant {variant}: {expect}");
    let sweep = match what.as_str() {
        "open-sweep" => true,
        "blob-purge" => false,
        w => panic!("usage: open-sweep or blob-purge, not {w}"),
    };
    match expect.split_whitespace().collect::<Vec<_>>()[..] {
        ["open"] => opens(dir, sweep),
        ["refuse", bits] => refuses(dir, bits),
        _ => panic!("expect.txt: {expect:?}"),
    }
}
