//! N−1 of an address a purge took from the comments (tools/n1/n1.sh `layout-addresses`), built
//! against the previous release, which doesn't know `@purged`.
//!
//! - **This build's store** (`$K2MB_N1_OUT/ours`, from this repo's `n1_addresses_producer`): three
//!   comments of which one was on a node named by a person's word, one had such a node proposed and
//!   one was moved to it and away; a purge took that word. Here every comment reads, the first as
//!   `orphaned` at `@purged`, the history too; a reply lands, a person moves the first to a node
//!   that is there, and the store rewrites.
//! - **The other way** (`$K2MB_N1_OUT/theirs`): a store of its own with a comment on such a node,
//!   then a version without it and a purge of the first. A release before `@purged` leaves the word in
//!   the comment's address; this repo's `n1_addresses_after` takes it out.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::anchor::AnchorState;
use k2_mpc_base::annot::{NewAnchor, NewComment, Reanchored, ThreadQuery};
use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::index::{
    Digest, DraftNode, IndexDraft, IndexLimits, IndexRefused, IndexSpec, IndexVerbs,
};
use k2_mpc_base::session::{
    AuditEvent, BlobPack, BlobSession, Config, ConnId, Host, Participant, ParticipantKind, Rights,
    SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore};

const VERBS: IndexVerbs = IndexVerbs::new("part list", "part show", "part diff", "part blame", None);
/// What stands in the store for an address a newer build's purge took.
const PURGED: &str = "@purged";

/// The file type of this repo's test pack: `KEY|kind|name|parent|visible|text|content` lines.
struct Lines;

impl BlobPack for Lines {
    fn index_spec(&self) -> Option<IndexSpec> {
        Some(IndexSpec::new("idx", 1, &VERBS))
    }
    fn index(
        &self,
        src: &mut dyn Read,
        _size: u64,
        _limits: &IndexLimits,
    ) -> Result<IndexDraft, IndexRefused> {
        let mut b = String::new();
        src.read_to_string(&mut b).map_err(IndexRefused::Read)?;
        let mut lines = b.lines();
        if lines.next() != Some("IDX") {
            return Err(IndexRefused::Unsupported);
        }
        let mut d = IndexDraft::new("fmt-1");
        for l in lines {
            let f: Vec<&str> = l.split('|').collect();
            let mut n = DraftNode::new(f[1], f[2], Digest::of(l.as_bytes()));
            n.key = Some(f[0].to_owned());
            d.nodes.push(n);
        }
        Ok(d)
    }
}

struct H(AtomicU64);
impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn manager(dir: &Path) -> (Arc<DocStore>, SessionManager) {
    std::fs::create_dir_all(dir).unwrap();
    let host = Arc::new(H(AtomicU64::new(2_000_000)));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.now_ms()),
    )
    .unwrap();
    let m = SessionManager::new(store.clone(), host, Config::default());
    (store, m.with_blob_store(Arc::new(blobs)))
}

fn open(m: &SessionManager, path: &str, bytes: Option<&[u8]>) -> (Arc<BlobSession>, ConnId) {
    let key = DocKey {
        space: "ws".into(),
        path: path.into(),
    };
    let mut src = bytes;
    let src = src.as_mut().map(|b| b as &mut dyn Read);
    let s = m.open_blob(Arc::new(Lines), &key, src).unwrap();
    index(&s);
    let who = Participant::new("owner", "Owner", "#111111", ParticipantKind::Person, "cli");
    let c = s.join(who, Stay::Held).unwrap().conn;
    (s, c)
}

fn index(s: &BlobSession) {
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().unwrap();
    }
}

fn main() {
    let dir = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    // docs opened, and what was read of them and held to what it must be (`n1.sh` wants both)
    let (mut opened, mut read) = (0, 0);
    {
        let (store, m) = manager(&dir.join("ours"));
        let (s, c) = open(&m, "a.idx", None);
        opened += 1;
        let all = s.comments(c, &ThreadQuery::new()).unwrap().threads;
        let bodies: Vec<_> = all.iter().map(|t| t.comments[0].body.as_deref()).collect();
        let want = ["on it", "where?", "by it"].map(Some);
        assert_eq!(bodies, want, "row: every comment reads here");
        read += 3;
        let at = all[0].anchor.key().map(ToString::to_string);
        assert_eq!(at.as_deref(), Some(PURGED), "row: an address like any other");
        let state = all[0].resolution.as_ref().map(|r| r.state);
        assert_eq!(state, Some(AnchorState::Orphaned), "row: that isn't found");
        let to = format!("{:?}", all[1].pending_anchor.as_ref().expect("a proposal").to);
        assert!(to.contains(PURGED), "row: the proposal's too: {to}");
        let log = s.annotation_log(c, None, 0, 100).unwrap();
        let gone = log.iter().filter(|e| format!("{:?}", e.to).contains(PURGED));
        assert_eq!(gone.count(), 2, "row: and the history's");
        read += 3;
        let t = all[0].id;
        s.reply(c, t, "from before".into(), vec![], vec![]).unwrap();
        let r = s.reanchor(c, t, NewAnchor::node("@n:9", None)).unwrap();
        assert!(matches!(r, Reanchored::Applied(_)), "row: a person moves it");
        drop(s);
        m.release().unwrap();
        store.rewrite_file().expect("row: the store rewrites");
        println!("N-1 ADDRESSES previous release: read, answered and moved what a purge left");
    }
    {
        let (store, m) = manager(&dir.join("theirs"));
        let name = "z4f0c9a7e51b2d836";
        let first = format!("IDX\n@ob:{name}|raster|{name}|-|1|-|-\n");
        let (s, c) = open(&m, "b.idx", Some(first.as_bytes()));
        opened += 1;
        let at = NewAnchor::node(format!("@ob:{name}"), None);
        s.comment(c, NewComment::new(at, "here")).unwrap();
        let v = s.status().unwrap().version;
        s.write_bytes(c, b"IDX\n@n:9|raster|Other|-|1|-|-\n", v).unwrap();
        index(&s);
        s.purge(c, Some(v)).unwrap();
        let left = store.scan_for(&[name.as_bytes()]).unwrap().len();
        // (a release that takes it leaves nothing: the newer build is told which this one is)
        std::fs::write(dir.join("theirs/left.txt"), left.to_string()).unwrap();
        read += 1;
        std::fs::write(dir.join("theirs/name.txt"), name).unwrap();
        drop(s);
        m.release().unwrap();
        println!("N-1 ADDRESSES previous release: its own purge left a name in {left} place(s)");
    }
    println!("N1-CHECKED opened={opened} read={read}");
}
