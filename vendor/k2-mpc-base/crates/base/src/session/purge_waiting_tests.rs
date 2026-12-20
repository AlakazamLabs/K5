//! Changes still waiting for a yes or no, at a purge (`docs/SESSIONS.md`, "Session::purge"): what
//! the agent wrote and the question stay, what the change replaced goes; the answer to the question
//! and the revert say so; the purge's door refuses without the owner's word to go ahead, and its
//! preview's token covers the set of waiting changes. Both engines. Plants (`MPC_BETA_PLANT`), each
//! caught at its row's assert: `purge-takes-waiting-whole`, `waiting-no-says-nothing`,
//! `purge-door-open`, `purge-token-unchecked`, `purge-token-by-count`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore, Seq};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
/// What the person wrote, what the agent put in its place, and a line that stays.
const OLD: &str = "qoldpersonwordsq";
const NEW: &str = "zagentwrotethisz";
const REST: &str = "kept line\n";

struct H(Arc<AtomicU64>);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &[u8]| crate::hash::sha256(&[label, &id.bytes()[..]].concat());
        Some(crate::NativeKeys::new(at(b"digest"), at(b"secret")))
    }
}

fn engines() -> &'static [bool] {
    match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    }
}

struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    mgr: SessionManager,
    s: Arc<Session>,
    /// The owner, the person the agent works for, the agent, and somebody else.
    own: ConnId,
    pat: ConnId,
    aide: ConnId,
    ed: ConnId,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    fn new(tag: &str, native: bool) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("k2mb-wait-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let root = dir.join("ws");
        std::fs::write(root.join("d.md"), REST).unwrap();
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let now = Arc::new(AtomicU64::new(1_800_000_000_000));
        let config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            native_beta: cfg!(feature = "native"),
            ..Config::default()
        };
        let mgr = SessionManager::new(store.clone(), Arc::new(H(now)), config);
        #[cfg(feature = "native")]
        let mgr = mgr.with_native_keys(Arc::new(Keys));
        #[allow(unused_mut)]
        let mut opts = OpenOptions::new();
        #[cfg(feature = "native")]
        if native {
            opts = opts.engine(DocEngine::Native);
        }
        let _ = native;
        let key = DocKey {
            space: "ws".into(),
            path: "d.md".into(),
        };
        let s = mgr
            .open_file_with(Arc::new(MD), &key, &root.join("d.md"), &root, &opts)
            .unwrap();
        let person = |pid: &str| {
            let p = Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab");
            s.join(p, Stay::Held).unwrap().conn
        };
        let (own, pat, ed) = (person("own"), person("pat"), person("ed"));
        let agent = Participant::new("aide", "aide", "#654321", ParticipantKind::Agent, "cli")
            .on_behalf_of("pat");
        let aide = s.join(agent, Stay::Held).unwrap().conn;
        Fx {
            dir,
            store,
            mgr,
            s,
            own,
            pat,
            aide,
            ed,
        }
    }

    fn text(&self) -> String {
        self.s.read(self.own).unwrap().text_by_root[0].1.to_string()
    }

    /// One hunk by `c`: `start..end` (bytes) becomes `insert`. Returns the change.
    fn edit(&self, c: ConnId, start: usize, end: usize, insert: &str) -> Seq {
        let hunks = vec![Hunk {
            start,
            end,
            insert: insert.into(),
        }];
        let root = ROOT.to_owned();
        let e = vec![Edit::Text { root, hunks }];
        self.s.edit(c, e, None).unwrap().version
    }

    /// pat writes `OLD`; the agent, for pat, puts `NEW` in its place: that change waits.
    fn waiting(tag: &str, native: bool) -> (Self, Seq) {
        let f = Self::new(tag, native);
        f.edit(f.pat, 0, 0, "a  b\n");
        f.edit(f.pat, 2, 2, OLD);
        let seq = f.edit(f.aide, 2, 2 + OLD.len(), NEW);
        let a = f.s.approval(f.pat, seq).unwrap().unwrap();
        assert_eq!(a.state, ApprovalState::Pending, "control: the change waits");
        (f, seq)
    }

    fn id(&self) -> crate::store::DocId {
        self.store.find(&self.s.key().unwrap()).unwrap().unwrap()
    }

    fn record(&self, seq: Seq) -> crate::store::RevertRecord {
        self.store.revert_record(self.id(), seq).unwrap().unwrap()
    }

    /// The store file's byte scan for `mark`: how many findings.
    fn found(&self, mark: &str) -> usize {
        self.store.scan_for(&[mark.as_bytes()]).unwrap().len()
    }

    fn history(&self) -> PurgeRequest {
        PurgeRequest::new(PurgeScope::History)
    }
}

fn inserted(rec: &crate::store::RevertRecord) -> String {
    rec.roots
        .iter()
        .flat_map(|r| &r.hunks)
        .map(|h| h.insert.as_str())
        .collect()
}

/// A purge of the whole history with a change still waiting: what the agent wrote stays in its
/// record and the question stays; what it replaced is gone from the store file.
#[test]
fn a_history_purge_keeps_what_a_waiting_change_wrote() {
    for &native in engines() {
        let (f, seq) = Fx::waiting("keeps", native);
        assert!(
            f.found(OLD) > 0,
            "control: the scan sees the old text first"
        );
        f.s.purge(f.own, f.history().even_if_waiting()).unwrap();
        let rec = f.record(seq);
        assert!(
            inserted(&rec).contains(NEW),
            "row: the waiting change keeps what the agent wrote (native {native}): {rec:?}"
        );
        assert_eq!(
            f.found(OLD),
            0,
            "row: what it replaced is gone (native {native})"
        );
        let a = f.s.approval(f.pat, seq).unwrap().unwrap();
        assert_eq!(a.state, ApprovalState::Pending, "row: the question stays");
        assert_eq!(
            f.text(),
            format!("a {NEW} b\n{REST}"),
            "row: the text is as it was"
        );
    }
}

/// After that purge the question's answer says the replaced text went, a "no" says it too and
/// leaves the text as it was, and the revert that follows takes out only the agent's text and says
/// the same.
#[test]
fn a_no_after_the_purge_says_the_replaced_text_went() {
    const SAID: &str =
        "The text this change replaced was deleted for good, so a no takes out only the agent's text.";
    for &native in engines() {
        let (f, seq) = Fx::waiting("no", native);
        f.s.purge(f.own, f.history().even_if_waiting()).unwrap();
        let a = f.s.approval(f.pat, seq).unwrap().unwrap();
        assert_eq!(
            a.purged.map(|p| p.sentence()),
            Some(SAID),
            "row: the question says the replaced text went (native {native})"
        );
        let no =
            f.s.set_approval(f.pat, seq, ApprovalState::Declined)
                .unwrap();
        assert_eq!(
            no.purged.map(|p| p.sentence()),
            Some(SAID),
            "row: the no says it"
        );
        assert_eq!(
            f.text(),
            format!("a {NEW} b\n{REST}"),
            "row: a no alone changes no text"
        );
        let out = f.s.revert(f.pat, seq, false).unwrap();
        let UndoOutcome::Applied { result, .. } = out else {
            panic!("row: the revert applies: {out:?}");
        };
        assert_eq!(
            result.waiting_purged.map(|p| p.sentence()),
            Some(SAID),
            "row: the revert says it"
        );
        assert_eq!(
            f.text(),
            format!("a  b\n{REST}"),
            "row: the revert took out only the agent's text (native {native})"
        );
    }
}

/// A waiting change that only deleted: after the purge its question says a no only closes it.
#[test]
fn a_waiting_change_that_only_deleted_says_a_no_only_closes_it() {
    for &native in engines() {
        let f = Fx::new("onlydel", native);
        f.edit(f.pat, 0, 0, "a  b\n");
        f.edit(f.pat, 2, 2, OLD);
        let seq = f.edit(f.aide, 2, 2 + OLD.len(), "");
        f.s.purge(f.own, f.history().even_if_waiting()).unwrap();
        assert_eq!(f.found(OLD), 0, "row: what it deleted is gone");
        let no =
            f.s.set_approval(f.pat, seq, ApprovalState::Declined)
                .unwrap();
        assert_eq!(
            no.purged.map(|p| p.sentence()),
            Some(
                "The text this change deleted was deleted for good: a no only closes the question."
            ),
            "row: the no says there is nothing to put back (native {native})"
        );
        // the revert that follows has nothing to put back: its piece reads as erased
        let was = f.text();
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            f.s.revert(f.pat, seq, false)
        }));
        assert!(
            matches!(&out, Ok(Ok(UndoOutcome::Conflicts { conflicts, .. })) if conflicts.iter().all(|c| c.kind == ConflictKind::Erased)),
            "row: the revert of a change that only deleted says it was erased (native {native}): {:?}",
            out.as_ref().map(|r| r.as_ref().map(|_| ()))
        );
        assert_eq!(f.text(), was, "row: the text is as it was");
    }
}

/// The door: a purge that would reach a waiting change, without the owner's word to go ahead,
/// refuses with the changes' ids and deletes nothing; with it, it goes ahead; with no change
/// waiting, it needs none.
#[test]
fn the_door_refuses_without_the_word_to_go_ahead() {
    for &native in engines() {
        let (f, seq) = Fx::waiting("door", native);
        let before = f.record(seq);
        let err = match f.s.purge(f.own, f.history()) {
            Err(e) => e,
            Ok(_) => {
                panic!("row: refused at the door, with the id (native {native}): it went ahead")
            }
        };
        assert_eq!(
            err,
            SessionError::PurgeWaiting { waiting: vec![seq] },
            "row: refused at the door, with the id (native {native})"
        );
        assert_eq!(
            err.to_string(),
            "1 change is still waiting for a yes or no. Decide it first, or delete the history \
             anyway.",
            "row: the owner's sentence"
        );
        assert_eq!(f.report_exit(&err), 2, "row: exit 2");
        assert!(f.found(OLD) > 0, "row: nothing was deleted");
        assert_eq!(f.record(seq), before, "row: the record is as it was");
        f.s.purge(f.own, f.history().even_if_waiting()).unwrap();
        assert_eq!(f.found(OLD), 0, "row: with the word it goes ahead");
        // no change waiting (the text taken out by its writer): no word needed
        let g = Fx::new("door-none", native);
        g.edit(g.pat, 0, 0, "a  b\n");
        g.edit(g.pat, 2, 2, OLD);
        g.edit(g.pat, 2, 2 + OLD.len(), "");
        g.s.purge(g.own, g.history()).unwrap();
        assert_eq!(g.found(OLD), 0, "control: nothing waits, it goes ahead");
    }
}

impl Fx {
    fn report_exit(&self, e: &SessionError) -> u8 {
        e.report().exit()
    }
}

/// The preview: the waiting changes by id, its sentence, nothing changed in the store; its token
/// lets the purge through while nothing changed, and without a token the purge goes through too.
#[test]
fn the_preview_lists_the_waiting_changes_and_changes_nothing() {
    for &native in engines() {
        let (f, seq) = Fx::waiting("preview", native);
        f.s.flush(f.own).unwrap();
        let bytes = f.store.file_bytes_for_tests().unwrap();
        let p = f.s.purge_preview(f.own, &f.history()).unwrap();
        assert_eq!(
            p.waiting,
            vec![seq],
            "row: the waiting change by id (native {native})"
        );
        assert_eq!(
            p.waiting_line().as_deref(),
            Some(
                "1 change is still waiting for a yes or no. Decide it first if you may want the \
                 old text back."
            ),
            "row: the preview's sentence"
        );
        assert!(
            f.store.file_bytes_for_tests().unwrap() == bytes,
            "row: the preview left every byte of the store as it was"
        );
        let before = f.record(seq);
        f.s.purge(f.own, f.history().with_token(p.token).even_if_waiting())
            .unwrap();
        assert_ne!(
            f.record(seq),
            before,
            "control: the token held, the purge ran"
        );
        assert_eq!(f.found(OLD), 0, "control: it took what the preview said");
        // without a token, as before previews
        let (g, _) = Fx::waiting("notoken", native);
        g.s.purge(g.own, g.history().even_if_waiting()).unwrap();
        assert_eq!(g.found(OLD), 0, "control: no token, it goes through");
    }
}

/// The token covers the set of waiting changes: one more since the preview, one fewer (approved,
/// or declined), and one decided while another came to wait (the same count): each refused with
/// nothing deleted and the new preview; that new preview's token then goes through.
#[test]
fn the_token_covers_the_set_of_waiting_changes() {
    for &native in engines() {
        let cases = ["one more", "approved", "declined", "same count"];
        for case in cases {
            let (f, s1) = Fx::waiting("token", native);
            let p = f.s.purge_preview(f.own, &f.history()).unwrap();
            let now = match case {
                "one more" => {
                    let s2 = f.edit(f.aide, 3 + NEW.len(), 4 + NEW.len(), "c");
                    vec![s1, s2]
                }
                "approved" | "declined" => {
                    let st = match case {
                        "approved" => ApprovalState::Approved,
                        _ => ApprovalState::Declined,
                    };
                    f.s.set_approval(f.pat, s1, st).unwrap();
                    Vec::new()
                }
                _ => {
                    f.s.set_approval(f.pat, s1, ApprovalState::Approved)
                        .unwrap();
                    let s2 = f.edit(f.aide, 3 + NEW.len(), 4 + NEW.len(), "c");
                    vec![s2]
                }
            };
            let req = f.history().with_token(p.token.clone()).even_if_waiting();
            let err = match f.s.purge(f.own, req) {
                Err(e) => e,
                Ok(_) => {
                    panic!("row: {case}: refused to look again (native {native}): it went ahead")
                }
            };
            let SessionError::PurgeLookAgain { preview } = &err else {
                panic!("row: {case}: refused to look again (native {native}): {err:?}");
            };
            assert_eq!(preview.waiting, now, "row: {case}: the new preview's ids");
            assert_eq!(
                err.to_string(),
                "Something changed since you looked. Look again before you delete.",
                "row: the owner's sentence"
            );
            assert!(f.found(OLD) > 0, "row: {case}: nothing was deleted");
            let req = f
                .history()
                .with_token(preview.token.clone())
                .even_if_waiting();
            f.s.purge(f.own, req).unwrap();
            assert_eq!(f.found(OLD), 0, "row: {case}: the new token goes through");
        }
    }
}

/// A purge by text reaching a waiting change: its door, then the replaced side goes and what the
/// agent wrote stays; a replaced side with more than the text goes whole and is counted; and where
/// the purged text is what the agent wrote (taken out of the live text since), the whole hunk goes.
#[test]
fn a_text_purge_takes_the_replaced_side_of_a_waiting_change() {
    for &native in engines() {
        // exactly the text
        let (f, seq) = Fx::waiting("text", native);
        let text = || PurgeRequest::new(PurgeScope::Text(OLD.into()));
        let err = match f.s.purge(f.own, text()) {
            Err(e) => e,
            Ok(_) => panic!("row: the door (native {native}): it went ahead"),
        };
        assert_eq!(
            err,
            SessionError::PurgeWaiting { waiting: vec![seq] },
            "row: the door (native {native})"
        );
        let out = f.s.purge(f.own, text().even_if_waiting()).unwrap();
        let rec = f.record(seq);
        assert!(
            inserted(&rec).contains(NEW),
            "row: what the agent wrote stays: {rec:?}"
        );
        assert_eq!(f.found(OLD), 0, "row: the text is gone");
        assert_eq!(out.counts.whole_changes, 0, "row: nothing went wider");
        // more than the text in the replaced side
        let g = Fx::new("text-more", native);
        g.edit(g.pat, 0, 0, "a  b\n");
        g.edit(g.pat, 2, 2, OLD);
        g.edit(g.pat, 2 + OLD.len(), 2 + OLD.len(), " and more");
        let seq = g.edit(g.aide, 2, 2 + OLD.len() + " and more".len(), NEW);
        let out = g.s.purge(g.own, text().even_if_waiting()).unwrap();
        assert!(
            inserted(&g.record(seq)).contains(NEW),
            "row: what the agent wrote stays"
        );
        let rec = g.record(seq);
        assert!(
            rec.roots
                .iter()
                .flat_map(|r| &r.hunks)
                .all(|h| h.deleted.is_empty()),
            "row: the whole replaced side went: {rec:?}"
        );
        assert_eq!(out.counts.whole_changes, 1, "row: and is counted");
        // the purged text is what the agent wrote, taken out of the live text since
        let h = Fx::new("text-agent", native);
        h.edit(h.pat, 0, 0, "a  b\n");
        h.edit(h.pat, 2, 2, OLD);
        let seq = h.edit(h.aide, 2, 2 + OLD.len(), NEW);
        h.edit(h.ed, 2, 2 + NEW.len(), "");
        let req = PurgeRequest::new(PurgeScope::Text(NEW.into())).even_if_waiting();
        h.s.purge(h.own, req).unwrap();
        let rec = h.record(seq);
        assert!(
            !inserted(&rec).contains(NEW) && h.found(NEW) == 0,
            "row: what the agent wrote went with the hunk (native {native}): {rec:?}"
        );
    }
}

/// A person's removal never stops at the door: it goes ahead with changes waiting, counts those it
/// reached, and closes the removed person's own (made by them as the agent, or made for them) as
/// settled by the kit's erasure; somebody else's waiting change keeps its question.
#[test]
fn a_removal_goes_ahead_and_closes_the_persons_own_waiting_changes() {
    for &native in engines() {
        for removed in ["aide", "pat"] {
            let (f, s1) = Fx::waiting("removal", native);
            let other = Participant::new("bot", "bot", "#654321", ParticipantKind::Agent, "cli")
                .on_behalf_of("ed");
            let bot = f.s.join(other, Stay::Held).unwrap().conn;
            // the bot, for ed, changes the "b" pat wrote in the first line
            let s2 = f.edit(bot, 3 + NEW.len(), 4 + NEW.len(), "c");
            let req = PurgeRequest::new(PurgeScope::Participant {
                pid: removed.into(),
                pseudonym: "erased-1".into(),
            });
            let out = match f.s.purge(f.own, req) {
                Ok(out) => out,
                Err(e) => panic!("row: the removal of {removed} goes ahead (native {native}): {e}"),
            };
            let a1 = f.s.approval(f.own, s1).unwrap().unwrap();
            assert!(
                a1.is_erased(),
                "row: the removal of {removed} closed their waiting change: {a1:?}"
            );
            let a2 = f.s.approval(f.own, s2).unwrap().unwrap();
            assert_eq!(
                a2.state,
                ApprovalState::Pending,
                "row: somebody else's waiting change keeps its question"
            );
            assert!(
                out.counts.waiting_changes >= 1,
                "row: the answer counts the waiting changes it reached: {:?}",
                out.counts
            );
        }
    }
}

/// The kit's own pids ("kit:" and on, the erasure's among them) are never a participant's: a join
/// as one, or on behalf of one, is refused.
#[test]
fn a_kit_pid_is_never_a_participant() {
    let f = Fx::new("kitpid", false);
    let as_kit = Participant::new(
        crate::store::ERASURE_PID,
        "x",
        "#123456",
        ParticipantKind::Person,
        "tab",
    );
    assert!(
        matches!(
            f.s.join(as_kit, Stay::Held),
            Err(SessionError::BadParticipant(_))
        ),
        "row: a join as the erasure's pid is refused"
    );
    let for_kit = Participant::new("aide2", "aide2", "#123456", ParticipantKind::Agent, "cli")
        .on_behalf_of(crate::store::ERASURE_PID);
    assert!(
        matches!(
            f.s.join(for_kit, Stay::Held),
            Err(SessionError::BadParticipant(_))
        ),
        "row: a join on behalf of it is refused"
    );
}
