//! A purge that has committed finishes: when the saved versions it couldn't search can't be listed
//! again after its commit, it says how many it left all the same, and `Purged` is raised.
//!
//! Plant (`MPC_BETA_PLANT`): `purge-stops-at-unread-versions` (the listing's error is the purge's
//! again) caught at the row's own assert, "answers Ok after its commit".

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::doc::Edit;
use crate::store::damage::{damage_version, How, FAIL_FIND_UNREAD};
use crate::store::{DocKey, DocStore};
use crate::text::diff::Hunk;

const ROOT: &str = TextFilePack::ROOT;
/// Text no other byte of the store's file holds.
const SECRET: &str = "zq8-only-in-a-saved-version-0003";

struct H(AtomicU64, Mutex<Vec<AuditEvent>>);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, ev: &AuditEvent) {
        self.1.lock().unwrap().push(ev.clone());
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "notes.md".into(),
    }
}

fn md() -> Arc<dyn Pack> {
    Arc::new(TextFilePack::new("markdown", 4 << 20))
}

fn ann() -> Participant {
    Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "tab")
}

fn edit(s: &Session, c: ConnId, start: usize, end: usize, insert: &str) {
    let hunks = vec![Hunk {
        start,
        end,
        insert: insert.into(),
    }];
    let root = ROOT.to_owned();
    s.edit(c, vec![Edit::Text { root, hunks }], None).unwrap();
}

/// A version that doesn't read, which a purge by text passes over; then the listing of such
/// versions after the commit fails. The purge answers `Ok`, raises `Purged`, and counts the
/// version it couldn't search (`NotReached::UnreadableVersions`), from its own count.
#[test]
fn a_purge_whose_unread_listing_fails_after_its_commit_finishes() {
    let dir = std::env::temp_dir().join(format!("k2mb-purge-event-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let (ws, file) = (dir.join("ws"), dir.join("ws/notes.md"));
    let db = dir.join("docs.redb");
    fs::write(&file, "hello\n").unwrap();
    let h = H(AtomicU64::new(1_800_000_000_000), Mutex::new(Vec::new()));
    let host = Arc::new(h);
    let config = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        ..Config::default()
    };
    // the secret in a version of its own, then gone from the text
    let (id, vid) = {
        let store = Arc::new(DocStore::open(&db).unwrap());
        let mgr = SessionManager::new(store.clone(), host.clone(), config.clone());
        let s = mgr.open_file(md(), &key(), &file, &ws).unwrap();
        let c = s.join(ann(), Stay::Held).unwrap().conn;
        edit(&s, c, 6, 6, SECRET);
        let vid = s.name_version(c, "with it", None).unwrap();
        edit(&s, c, 6, 6 + SECRET.len(), "");
        s.name_version(c, "after it", None).unwrap();
        s.flush(c).unwrap();
        s.leave(c).unwrap();
        drop(s);
        mgr.release().unwrap();
        (store.find(&key()).unwrap().unwrap(), vid)
    };
    damage_version(&db, id, vid, How::Garbage);

    let store = Arc::new(DocStore::open(&db).unwrap());
    let mgr = SessionManager::new(store.clone(), host.clone(), config);
    let s = mgr.open_file(md(), &key(), &file, &ws).unwrap();
    let c = s.join(ann(), Stay::Held).unwrap().conn;
    let purged = || {
        let events = host.1.lock().unwrap();
        let n = events
            .iter()
            .filter(|e| matches!(e, AuditEvent::Purged { .. }));
        n.count()
    };
    let before = purged();
    FAIL_FIND_UNREAD.with(|f| f.set(true));
    let out = s.purge(c, PurgeRequest::new(PurgeScope::Text(SECRET.into())));
    FAIL_FIND_UNREAD.with(|f| f.set(false));
    let out = match out {
        Ok(out) => out,
        Err(e) => panic!("row: the purge answers Ok after its commit: {e}"),
    };
    assert_eq!(purged(), before + 1, "row: `Purged` is raised");
    assert!(
        out.not_reached.contains(&NotReached::UnreadableVersions(1)),
        "row: the version it couldn't search is counted: {:?}",
        out.not_reached
    );
    assert!(out.rewrite.is_some(), "row: the rewrite ran");
    println!("PURGE-EVENT: Ok, Purged raised, UnreadableVersions(1)");
    s.leave(c).unwrap();
    drop(s);
    let _ = mgr.release();
    let _ = fs::remove_dir_all(&dir);
}
