//! N−1 of a waiting change's record after a purge (tools/n1/n1.sh `layout-waiting`), built against
//! the previous release. The store comes from this repo's `n1_waiting_producer`: an agent's change,
//! still waiting for a yes or no, whose record piece kept what the agent wrote and lost what it
//! replaced (its id in `waiting.seq`). The previous release must open the store, read that piece as
//! taken whole, never refuse it and never read it as whole text: its revert of the change conflicts
//! as erased, and the agent's text stays. It then rewrites the store, which this repo's
//! `n1_waiting_after` reads back.
//!
//! From v0.29.0 (the feature `prev029`) the previous release does what this build does: its revert
//! of the change applies, says what the purge took, and takes out only the agent's text.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::session::{
    ApprovalState, AuditEvent, ConflictKind, Config, Host, OpenOptions, Participant,
    ParticipantKind, Rights, SessionManager, Stay, TextFilePack, UndoOutcome,
};
use k2_mpc_base::store::{DocKey, DocStore};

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

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const NEW: &str = "zagentwrotethisz";

fn main() {
    let dir = std::env::current_dir().unwrap();
    let seq: u64 = std::fs::read_to_string(dir.join("waiting.seq"))
        .expect("the producer's waiting.seq")
        .trim()
        .parse()
        .unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let mgr = SessionManager::new(
        store.clone(),
        Arc::new(H(AtomicU64::new(1_793_800_000_000))),
        Config::default(),
    );
    let key = DocKey {
        space: "ws".into(),
        path: "waiting.md".into(),
    };
    let s = mgr
        .open_with(Arc::new(MD), &key, None, &OpenOptions::new())
        .unwrap();
    let pat = s
        .join(
            Participant::new("pat", "pat", "#111111", ParticipantKind::Person, "tab"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    let text = || s.read(pat).unwrap().text_by_root[0].1.clone();
    let want = format!("a {NEW} b\nkept line\n");
    assert_eq!(text(), want, "the text the producer left");
    let a = s.approval(pat, seq).unwrap().expect("the approval");
    assert_eq!(a.state, ApprovalState::Pending, "the change still waits");
    #[cfg(feature = "prev029")]
    {
        // v0.29.0: session/live/history.rs:738, :843 (store/mod.rs:1896-1915), as this build's
        // n1_waiting_after asserts
        match s.revert(pat, seq, false).unwrap() {
            UndoOutcome::Applied { result, .. } => assert_eq!(
                result.waiting_purged,
                Some(k2_mpc_base::session::WaitingPurged::Replaced),
                "the previous release's revert says what the purge took"
            ),
            o => panic!("the previous release's revert applies: {o:?}"),
        }
        assert_eq!(
            text(),
            "a  b\nkept line\n",
            "the previous release's revert took out only the agent's text"
        );
        println!("the waiting change's revert applied; only the agent's text went");
    }
    #[cfg(not(feature = "prev029"))]
    {
        match s.revert(pat, seq, false).unwrap() {
            UndoOutcome::Conflicts { conflicts, .. } => assert!(
                !conflicts.is_empty() && conflicts.iter().all(|c| c.kind == ConflictKind::Erased),
                "the previous release reads the piece as taken whole: {conflicts:?}"
            ),
            o => panic!("the previous release's revert conflicts as erased: {o:?}"),
        }
        assert_eq!(text(), want, "the agent's text stays");
        println!("the waiting change's piece read as taken whole; its revert conflicts as erased");
    }
    mgr.release().unwrap();
    drop((s, mgr));
    store.check_rewritable().expect("the previous release knows every table");
    store.rewrite_file().expect("the previous release rewrites the store");
    println!("store rewritten");
    println!("N-1 WAITING (older side) OK");
}
