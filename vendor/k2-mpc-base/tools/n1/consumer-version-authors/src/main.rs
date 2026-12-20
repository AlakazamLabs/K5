//! N−1 of who wrote a version and who named it (tools/n1/n1.sh `layout-version-authors`), built
//! against a previous release that doesn't know the tables (`version_people`, `version_authors`,
//! `blob_version_namers`) nor the required feature they come with (bit 4, the history details).
//! This build's `n1_version_authors_producer` gives it two stores of the same docs (`a.md` and the
//! any-file `b.bin`):
//!
//! - `version-authors`, written with the history details on: it refuses the store at open, by the
//!   bit (`MPC-E502`, "bit 4"), the store's file unchanged;
//! - `version-authors-off`, written with them off: it reads a version this build cut and named,
//!   gives a version another name, drops the newest one and cuts its own, then purges the history,
//!   removes a person (live and any-file) and rewrites the store, each as in a store of its own.
//!
//! Its line `N1-CHECKED read=<texts held to what they must be> refused=<refusals> cleaned=<purges
//! and rewrites done>` is what the script wants, none of them zero.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::errors::Refusal;
use k2_mpc_base::session::{
    AnyFile, AuditEvent, Config, Host, Participant, ParticipantKind, PurgeRequest, PurgeScope,
    Rights, SessionError, SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore, StoreError};

const ROOT: &str = TextFilePack::ROOT;
const ANN: &str = "ann.lee.smith@example.test";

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

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

/// The store written with the history details: refused at open, by the bit, its bytes unchanged.
fn refused_at_open(db: &Path) -> u32 {
    let before = fs::read(db).unwrap();
    match DocStore::open(db) {
        Ok(_) => panic!("row: a store with the history details opened here"),
        Err(e @ StoreError::UnknownFeatures { .. }) => {
            assert_eq!(e.report().id(), "MPC-E502", "the refusal's code");
            let said = e.to_string();
            assert!(said.contains("bit 4"), "the refusal names the bit: {said}");
            println!("N-1 VERSION AUTHORS the store with the details refused at open: {e}");
        }
        Err(e) => panic!("row: refused as a newer kit's feature, not {e:?}"),
    }
    assert!(fs::read(db).unwrap() == before, "row: the refused store's file");
    1
}

fn main() {
    let out: PathBuf = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    let refused = refused_at_open(&out.join("version-authors").join("docs.redb"));

    let dir = out.join("version-authors-off");
    let db = dir.join("docs.redb");
    let host = Arc::new(H(AtomicU64::new(1_900_000_000_000)));
    let store = Arc::new(DocStore::open(&db).unwrap());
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
    let person = |pid: &str| Participant::new(pid, pid, "#654321", ParticipantKind::Person, "tab");
    let pack = Arc::new(TextFilePack::new("markdown", 4 << 20));
    let s = m.open(pack, &key("a.md"), None).unwrap();
    let own = s.join(person("own"), Stay::Held).unwrap().conn;

    let all = s.versions(own).unwrap();
    let id = |name: &str| {
        let v = all.iter().find(|v| v.name.as_deref() == Some(name));
        v.unwrap_or_else(|| panic!("control: the version {name:?}")).id
    };
    let mut read = 0;
    let mut holds = |v: u64, want: &str| {
        assert_eq!(s.show(own, v).unwrap()[0].1, want, "version {v}");
        read += 1;
    };
    holds(id("ann's name"), "ann\nbea\n");
    holds(id("ann's other name"), "ann\nbea\nann again\n");
    let doc = store.find(&key("a.md")).unwrap().unwrap();
    s.name_version(own, "the older kit's name", Some(id("ann's other name")))
        .unwrap();
    // the newest has no name: it goes, and the next one takes its id
    let last = all.last().unwrap();
    assert!(last.name.is_none(), "control: the newest can go");
    store.delete_version(doc, last.id).unwrap();
    s.replace_text(own, ROOT, "ann\nbea\nann again\nthe older kit's\n")
        .unwrap();
    let mine = s.name_version(own, "the older kit's own", None).unwrap();
    assert_eq!(mine, last.id, "control: the same id again");
    holds(mine, "ann\nbea\nann again\nthe older kit's\n");

    // what a store of its own takes: a purge, a person's removal (live and any-file), a rewrite
    let b = m.open_blob(Arc::new(AnyFile), &key("b.bin"), None).unwrap();
    let bo = b.join(person("own"), Stay::Held).unwrap().conn;
    let mut cleaned = 0;
    let mut done = |what: &str, r: Result<(), SessionError>| {
        if let Err(e) = r {
            panic!("row: {what}: refused on a store without the history details: {e:?}");
        }
        println!("N-1 VERSION AUTHORS {what}: done");
        cleaned += 1;
    };
    let purge = |scope| s.purge(own, PurgeRequest::new(scope)).map(drop);
    done("a purge of the history", purge(PurgeScope::History));
    let person = PurgeScope::Participant {
        pid: ANN.into(),
        pseudonym: "user-1".into(),
    };
    done("a person's removal", purge(person));
    let r = b.erase_participant(bo, ANN, "user-1").map(drop);
    done("a person's removal, any file", r);
    let r = store.rewrite_file().map(drop);
    done("a rewrite", r.map_err(SessionError::Store));
    drop((s, b));
    m.release().unwrap();
    println!("N1-CHECKED read={read} refused={refused} cleaned={cleaned}");
}
