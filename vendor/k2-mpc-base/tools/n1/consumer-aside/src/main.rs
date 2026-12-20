//! N−1 of the docs set aside (tools/n1/n1.sh `layout-aside`), built against a previous release that
//! doesn't know them. This build keeps what it knows of each in `meta` rows (`store/aside.rs`), and
//! moves the doc to a key of its own in `paths`. On this build's store (`n1_aside_producer`: in space
//! `ws`, `kept.md` and `del.md` set aside and `plain.md`; in `ws2`, `gone.md` set aside and
//! `other.md`) the previous release:
//!
//! - opens a doc of its own, edits it and purges its history: the purge rewrites the file;
//! - rewrites the file again, as a host may;
//! - deletes `del.md`'s doc set aside, by its id, and the space `ws2` whole (`gone.md`'s doc set
//!   aside with `other.md`);
//! - finds `kept.md`'s doc set aside and `plain.md` where this build left them.
//!
//! Each step must go through: none is refused over these rows. What it leaves (every key, the deleted
//! docs' too) this build's `n1_aside_after` checks before its open erases the deleted docs' keys.
//! Its line `N1-CHECKED opened=<docs it opened> read=<steps that went as they must>` is what the
//! script wants, neither zero.
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::session::{
    AuditEvent, Config, Host, Participant, ParticipantKind, PurgeRequest, PurgeScope, Rights,
    SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore};

const ROOT: &str = TextFilePack::ROOT;

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn key(space: &str, path: &str) -> DocKey {
    DocKey {
        space: space.into(),
        path: path.into(),
    }
}

/// The key this build gives doc `id` set aside in `space`.
fn aside(space: &str, id: u64) -> DocKey {
    key(space, &format!("\u{1}aside/{id:020}"))
}

fn main() {
    let dir: PathBuf = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    let dir = dir.join("aside");
    let ids: Vec<u64> = std::fs::read_to_string(dir.join("ids"))
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let (kept, del, gone) = (ids[0], ids[1], ids[2]);
    let host = Arc::new(H(AtomicU64::new(1_900_000_000_000)));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(|| 1_900_000_000_000),
    )
    .unwrap();
    let mut config = Config::default();
    config.edit_rate_per_s = 1_000_000;
    config.edit_burst = 1_000_000;
    let m = SessionManager::new(store.clone(), host, config).with_blob_store(Arc::new(blobs));
    let mut read = 0;
    let mut went = |what: &str| {
        println!("N-1 ASIDE the previous release: {what}");
        read += 1;
    };
    assert_eq!(
        store.find(&aside("ws", kept)).unwrap(),
        Some(kept),
        "control: kept"
    );
    assert_eq!(
        store.find(&aside("ws", del)).unwrap(),
        Some(del),
        "control: del"
    );
    assert_eq!(
        store.find(&aside("ws2", gone)).unwrap(),
        Some(gone),
        "control: gone"
    );

    // a purge of a doc of its own: it rewrites the file
    let pack = Arc::new(TextFilePack::new("markdown", 4 << 20));
    let s = m
        .open(pack, &key("ws", "purge.md"), Some(b"one\n"))
        .unwrap();
    let p = Participant::new("own", "own", "#654321", ParticipantKind::Person, "tab");
    let own = s.join(p, Stay::Held).unwrap().conn;
    s.replace_text(own, ROOT, "one\ntwo\n").unwrap();
    s.purge(own, PurgeRequest::new(PurgeScope::History))
        .unwrap_or_else(|e| panic!("row: a purge: {e:?}"));
    went("purged a doc's history");
    drop(s);
    m.release().unwrap();
    store
        .rewrite_file()
        .unwrap_or_else(|e| panic!("row: a rewrite: {e:?}"));
    went("rewrote the file");

    let k = store
        .delete_doc(del, 1_900_000_100_000)
        .unwrap_or_else(|e| panic!("row: the delete of a doc set aside: {e:?}"));
    assert_eq!(k, aside("ws", del), "row: by its own key");
    assert_eq!(store.find(&aside("ws", del)).unwrap(), None, "row: it went");
    went("deleted a doc set aside");
    let mut keys = store
        .delete_space("ws2", 1_900_000_100_000)
        .unwrap_or_else(|e| panic!("row: the delete of a space: {e:?}"));
    keys.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(
        keys,
        [aside("ws2", gone), key("ws2", "other.md")],
        "row: both"
    );
    went("deleted a space with a doc set aside");

    assert_eq!(
        store.find(&aside("ws", kept)).unwrap(),
        Some(kept),
        "row: kept stays"
    );
    assert!(
        store.find(&key("ws", "plain.md")).unwrap().is_some(),
        "row: plain.md stays"
    );
    went("found the others where they were");
    println!("N1-CHECKED opened=1 read={read}");
}
