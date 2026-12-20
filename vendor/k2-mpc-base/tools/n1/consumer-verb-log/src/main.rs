//! The previous release and a file type's verb logs (the `blob_verb_logs` table, which v0.28.0 was
//! the first to know) (tools/n1/n1.sh `layout-verb-log`): built against `<dir>/old`, the previous
//! release as hosts ship it, with the feature `knows` when it knows the table (its kit has the
//! verb log's calls only then).
//!
//! **`<dir>`, this build's store.** `<dir>/docs.redb` (and its blobs in `<dir>/blobs`) is a store
//! this repo's `n1_verb_log_producer` made: `a.idx`, a blob doc with no file, where three agents
//! each made a version with a verb and recorded its verb log (`<dir>/v.txt`, `e.txt` and `k.txt`,
//! with each log in `.log` and the argument only it holds in `.arg`), and a person wrote a version
//! on top (`<dir>/head.txt`, its bytes `<dir>/head.bytes`). As a host on this release does after a
//! rollback: the store opens; the doc is read (the head's bytes as written) and written (a new
//! version, `<dir>/prev.bytes`). Then:
//!
//! - a release that doesn't know the table (`refuses.rs`): a purge of `v`, an erasure of its agent
//!   and a rewrite of the store are refused before anything changes (`MPC-E502` `store_newer`,
//!   naming the table), the store file's bytes the same after each refusal as before it;
//! - one that does (`knows.rs`): it reads every log as this build recorded it, a rewrite of the
//!   store keeps them all, a purge of `v` takes its log and an erasure of `e`'s agent that
//!   version's, nothing of either left in the store file, and `k`'s log is as it was after both.
//!
//! This repo's `n1_verb_log_after` then reads what is left.
//!
//! **`produce <dir>`, the other way** (a release that knows the table only): a store of its own with
//! the same files beside it, its three logs recorded by this release, which this repo's
//! `n1_verb_log_prev_store` opens, as a host's update does.
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::session::{
    AnyFile, AuditEvent, BlobSession, Config, ConnId, Host, Participant, ParticipantKind, Rights,
    SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore};

#[cfg(feature = "knows")]
mod knows;
#[cfg(not(feature = "knows"))]
mod refuses;

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

fn num(dir: &Path, f: &str) -> u64 {
    fs::read_to_string(dir.join(f))
        .unwrap_or_else(|e| panic!("{f}: {e}"))
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("{f}: {e}"))
}

fn bytes_at(s: &BlobSession, c: ConnId, v: u64) -> Vec<u8> {
    let mut r = s.read_version(c, v).unwrap();
    let mut out = Vec::new();
    r.reader.read_to_end(&mut out).unwrap();
    out
}

/// A host's manager on `dir`'s store (made when there is none), its clock from `now`.
fn open(dir: &Path, now: u64) -> (Arc<DocStore>, SessionManager) {
    let store = match DocStore::open(dir.join("docs.redb")) {
        Ok(s) => Arc::new(s),
        Err(e) => panic!("row: the previous release opens a store with the verb log table: {e:?}"),
    };
    let host = Arc::new(H {
        now: AtomicU64::new(now),
    });
    let h = host.clone();
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || h.now_ms()),
        )
        .unwrap(),
    );
    // the release's Config is non-exhaustive: set its fields one by one
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    let m = SessionManager::new(store.clone(), host, c).with_blob_store(blobs);
    (store, m)
}

fn join(s: &BlobSession, pid: &str, kind: ParticipantKind) -> ConnId {
    s.join(Participant::new(pid, pid, "#123456", kind, "cli"), Stay::Held)
        .unwrap()
        .conn
}

/// This build's store, on this release (the file docs).
fn on_this_builds(dir: &Path) {
    let plant = std::env::var("MPC_N1_PLANT").unwrap_or_default();
    println!(
        "N-1 VERB LOG the previous release opens the store (plant: {})",
        if plant.is_empty() { "none" } else { &plant }
    );
    let (store, m) = open(dir, 1_930_000_000_000);
    println!("N-1 VERB LOG the store opened");
    let s = m
        .open_blob(Arc::new(AnyFile), &key("a.idx"), None)
        .unwrap_or_else(|e| panic!("row: the previous release opens a.idx: {e:?}"));
    let own = join(&s, "own", ParticipantKind::Person);
    let v = num(dir, "v.txt");
    let head = num(dir, "head.txt");
    let head_bytes = fs::read(dir.join("head.bytes")).unwrap();
    assert_eq!(s.status().unwrap().version, head, "row: a.idx's head");
    assert_eq!(bytes_at(&s, own, head), head_bytes, "row: the head's bytes");
    assert!(!bytes_at(&s, own, v).is_empty(), "row: v's bytes read");
    println!("N-1 VERB LOG a.idx read: head v{head} and v{v} (a version with a log)");
    let mut prev = head_bytes.clone();
    prev.extend_from_slice(b"#attr e=written-by-the-previous-release\n");
    let w = s
        .write_bytes(own, &prev, head)
        .unwrap_or_else(|e| panic!("row: the previous release writes a.idx: {e:?}"));
    assert!(w.changed, "row: the write recorded a version");
    fs::write(dir.join("prev.txt"), w.version.to_string()).unwrap();
    fs::write(dir.join("prev.bytes"), &prev).unwrap();
    println!("N-1 VERB LOG a.idx written: v{}", w.version);
    #[cfg(not(feature = "knows"))]
    refuses::refuses(&dir.join("docs.redb"), &store, &s, own, v);
    #[cfg(feature = "knows")]
    knows::keeps_and_erases(dir, &store, &s, own);
    drop(s);
    m.release().unwrap();
    println!("N-1 VERB LOG PREVIOUS RELEASE OK");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        #[cfg(feature = "knows")]
        ["produce", dir] => knows::produce(Path::new(dir)),
        [dir] => on_this_builds(Path::new(dir)),
        _ => panic!("usage: <dir> | produce <dir> (with the feature `knows`)"),
    }
}
