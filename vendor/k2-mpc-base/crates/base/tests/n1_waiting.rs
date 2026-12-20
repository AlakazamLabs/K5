//! N−1 of a waiting change's record after a purge (tools/n1/n1.sh `layout-waiting`,
//! `node-waiting`). `n1_waiting_producer` writes a store where an agent's change, made for a
//! person and still waiting for a yes or no, went through a whole-history purge: its record keeps
//! what the agent wrote and lost what it replaced. The previous release opens the store, reads
//! that record piece as taken whole (its revert of the change conflicts as erased, and the agent's
//! text stays), and rewrites the store; `n1_waiting_after` reads the record back as this build
//! wrote it (the revert takes out only the agent's text and says why). Both rows are `#[ignore]`d:
//! they read and write the directory `K2MB_N1_OUT` that n1.sh gives them. From v0.29.0
//! (`N1_PREV_029=1`) the previous release's revert does what this build's does, and the after row
//! finds only the agent's text gone.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::doc::Edit;
use k2_mpc_base::session::{
    ApprovalState, AuditEvent, Config, ConnId, Host, OpenOptions, Participant, ParticipantKind,
    PurgeRequest, PurgeScope, Rights, Session, SessionManager, Stay, TextFilePack, UndoOutcome,
    WaitingPurged,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::Hunk;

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

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const OLD: &str = "qoldpersonwordsq";
const NEW: &str = "zagentwrotethisz";

fn dir() -> PathBuf {
    let d = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    fs::create_dir_all(&d).unwrap();
    d
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "waiting.md".into(),
    }
}

struct Open {
    mgr: SessionManager,
    s: Arc<Session>,
    own: ConnId,
    pat: ConnId,
    aide: ConnId,
}

fn open(bytes: Option<&[u8]>) -> Open {
    let store = Arc::new(DocStore::open(dir().join("docs.redb")).unwrap());
    let mgr = SessionManager::new(
        store,
        Arc::new(H(AtomicU64::new(1_793_700_000_000))),
        Config::default(),
    );
    let s = mgr
        .open_with(Arc::new(MD), &key(), bytes, &OpenOptions::new())
        .unwrap();
    let join = |p: Participant| s.join(p, Stay::Held).unwrap().conn;
    let person = |pid: &str| Participant::new(pid, pid, "#111111", ParticipantKind::Person, "tab");
    let own = join(person("own"));
    let pat = join(person("pat"));
    let aide = join(
        Participant::new("aide", "aide", "#222222", ParticipantKind::Agent, "cli")
            .on_behalf_of("pat"),
    );
    Open {
        mgr,
        s,
        own,
        pat,
        aide,
    }
}

fn text(o: &Open) -> String {
    o.s.read(o.own).unwrap().text_by_root[0].1.clone()
}

fn edit(o: &Open, c: ConnId, start: usize, end: usize, insert: &str) -> u64 {
    let hunks = vec![Hunk {
        start,
        end,
        insert: insert.into(),
    }];
    let e = vec![Edit::Text {
        root: TextFilePack::ROOT.into(),
        hunks,
    }];
    o.s.edit(c, e, None).unwrap().version
}

#[test]
#[ignore = "tools/n1/n1.sh: writes the store the previous release's consumer reads"]
fn n1_waiting_producer() {
    let o = open(Some(b"kept line\n"));
    edit(&o, o.pat, 0, 0, "a  b\n");
    edit(&o, o.pat, 2, 2, OLD);
    let seq = edit(&o, o.aide, 2, 2 + OLD.len(), NEW);
    let req = PurgeRequest::new(PurgeScope::History).even_if_waiting();
    o.s.purge(o.own, req).unwrap();
    let a = o.s.approval(o.pat, seq).unwrap().expect("the approval");
    assert_eq!(
        (a.state, a.purged),
        (ApprovalState::Pending, Some(WaitingPurged::Replaced)),
        "n1_waiting_producer: the change waits, and what it replaced went"
    );
    assert_eq!(text(&o), format!("a {NEW} b\nkept line\n"));
    fs::write(dir().join("waiting.seq"), seq.to_string()).unwrap();
    o.mgr.release().unwrap();
    println!("N-1 WAITING (producer) OK: the waiting change is {seq}");
}

#[test]
#[ignore = "tools/n1/n1.sh: reads the store the previous release's consumer left"]
fn n1_waiting_after() {
    let o = open(None);
    let seq: u64 = fs::read_to_string(dir().join("waiting.seq"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // the previous release is v0.29.0 or later (N1_PREV_029, set by tools/n1/n1.sh)
    let prev_029 = match std::env::var("N1_PREV_029").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        v => panic!("N1_PREV_029: 0 or 1, not {v:?} (set by tools/n1/n1.sh)"),
    };
    let a = o.s.approval(o.pat, seq).unwrap().expect("the approval");
    assert_eq!(
        a.purged,
        Some(WaitingPurged::Replaced),
        "n1_waiting_after: the record piece is as this build wrote it"
    );
    if prev_029 {
        // v0.29.0: session/live/history.rs:738, :843: its revert applied as this build's does
        // below, so only the agent's text is gone
        assert_eq!(
            text(&o),
            "a  b\nkept line\n",
            "n1_waiting_after: the previous release's revert took out only the agent's text"
        );
        o.mgr.release().unwrap();
        println!("N-1 WAITING (this build) OK: the previous release's revert read back");
        return;
    }
    assert_eq!(
        text(&o),
        format!("a {NEW} b\nkept line\n"),
        "n1_waiting_after: the previous release left the agent's text"
    );
    let out = o.s.revert(o.pat, seq, false).unwrap();
    let UndoOutcome::Applied { result, .. } = out else {
        panic!("n1_waiting_after: the revert applies: {out:?}");
    };
    assert_eq!(result.waiting_purged, Some(WaitingPurged::Replaced));
    assert_eq!(
        text(&o),
        "a  b\nkept line\n",
        "n1_waiting_after: the revert took out only the agent's text"
    );
    o.mgr.release().unwrap();
    println!("N-1 WAITING (this build) OK");
}
