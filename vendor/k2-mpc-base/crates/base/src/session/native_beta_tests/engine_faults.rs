//! A doc on the native engine whose engine fails: the session loads it again from its store,
//! so the edit after the failed one lands, instead of every call being refused until the doc
//! unloads.
//!
//! The refusals that say so are the engine's own contract (`engine/native/fault.rs`):
//! an engine fault (an invariant broke: nothing more is read from the doc), `MPCE-E580` (a
//! stable-point record never reached the store), `MPCE-E1018` (another writer changed the
//! store), and `MPCE-E584` and `MPCE-E585` (a store switch the kit left open). Any other refusal
//! leaves the doc as it was and reloads nothing.
//!
//! The engine fault here is the adapter's test hook (`engine_call`): the engine's memory takes the
//! call and only its answer is lost, as a commit that fails part-way leaves it, so a doc that
//! isn't reloaded is out of step with its records. `MPCE-E580` is the engine's own.
//!
//! Plants (`MPC_BETA_PLANT`), each run alone: `engine-fault-not-reloaded` (the session takes an
//! engine refusal as an ordinary one), `faulted-doc-read` (the faulted doc's head read before
//! the reload), `lock-keeps-faulted-doc` (a fault met by a read isn't reloaded at the next call),
//! `save-not-read-again` (the look after a failed merge trusts the failed one's stat),
//! `merge-retries-without-limit` (a merge that keeps failing is tried at every look),
//! `write-back-retries-without-limit` (the tick's write-back tries it every time),
//! `open-refuses-an-unmerged-save` (an open whose merge fails is refused),
//! `write-back-over-a-failed-merge` (a write-back whose look failed writes all the same),
//! `unmerged-save-hidden-by-dirty` (the status says nothing of a save while the doc is dirty),
//! `left-alone-told-every-time` (the host told at each failure after the kit stopped),
//! `rollback-keeps-the-tries` (a store reopened after a failed commit leaves the tries it cost),
//! `purge-names-any-bytes` (a purge takes a file holding an unmerged save as synced).

use super::*;
use crate::doc::DocError;
use crate::engine::adapter_plant::{drop_next_s_record, fault_next, fault_waiting, EngineCall};
use kessel_crdt::codec::format::RecordIndex;
use kessel_crdt::refusal::{codes, Refusal, WalkBoundSite, WorkSpent};

/// An engine fault: an invariant broke.
fn fault() -> Refusal {
    Refusal::Invariant {
        name: "a row's fault",
    }
}

/// The engine code an error carries.
fn code(e: &SessionError) -> &'static str {
    match e {
        SessionError::Doc(DocError::Engine { code, .. }) => code,
        other => panic!("not an engine refusal: {other:?}"),
    }
}

/// The reloads the host was told of. Read from its events alone: no session call, so a reload
/// counted right after a failed call was that call's own.
fn reloads(f: &Fx) -> usize {
    let ev = f.host.events.lock().unwrap();
    ev.iter()
        .filter(|e| matches!(e, AuditEvent::Recovered { .. }))
        .count()
}

/// What a doc holds: its text, its version, its engine's head and stable point, and the
/// records its store holds, byte for byte.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    text: String,
    version: u64,
    head: (String, String),
    records: Vec<Vec<u8>>,
}

fn held(s: &Session, c: ConnId) -> Held {
    let r = s.read(c).unwrap();
    Held {
        text: r.text_by_root[0].1.clone(),
        version: r.version,
        head: s.native_head_for_tests().unwrap(),
        records: s.native_records_for_tests().unwrap().unwrap(),
    }
}

fn try_ins(s: &Session, c: ConnId, at: usize, t: &str) -> Result<(), SessionError> {
    let edits = vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![ins(at, t)],
    }];
    s.edit(c, edits, None).map(|_| ())
}

/// A native doc in a file, with two lines an agent typed, its file written back.
struct Doc {
    f: Fx,
    k: DocKey,
    s: Arc<Session>,
    bot: ConnId,
    own: ConnId,
}

fn doc(tag: &str) -> Doc {
    let f = fx(tag, config(true));
    let k = key("a.md");
    fs::write(f.file("a.md"), "keep\n").unwrap();
    let s = f.make_file(&k, "a.md", Col::Native);
    let own = s.join(person("own"), Stay::Held).unwrap().conn;
    let bot = s.join(agent("bot"), Stay::Held).unwrap().conn;
    edit(&s, bot, vec![ins(5, "one\n")]);
    edit(&s, bot, vec![ins(9, "two\n")]);
    s.flush(bot).unwrap();
    assert_eq!(text(&s, bot), "keep\none\ntwo\n", "control: the doc");
    f.host.events.lock().unwrap().clear();
    Doc { f, k, s, bot, own }
}

impl Doc {
    /// The next edit lands on `before`, with no reload past the `reloads` there were, and the
    /// doc opens again from its store with that text.
    fn goes_on(self, what: &str, before: &Held, told: usize) {
        let Doc {
            mut f, k, s, bot, ..
        } = self;
        let next = try_ins(&s, bot, 0, "next\n");
        assert!(
            next.is_ok(),
            "row: {what}: the edit after the failed call lands: {next:?}"
        );
        let live = text(&s, bot);
        assert_eq!(
            live,
            format!("next\n{}", before.text),
            "row: {what}: on the text before the failed call"
        );
        assert_eq!(reloads(&f), told, "row: {what}: no other reload");
        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        let r = s.join(agent("reader"), Stay::Held).unwrap();
        assert_eq!(
            text(&s, r.conn),
            live,
            "row: {what}: the store holds the live text"
        );
    }
}

/// `attempt`, a call that makes a change, with an engine fault in it: the call
/// is refused with the engine's error, the session reloaded the doc in that call, the doc is the
/// one before it (text, version, the engine's head and stable point, the stored records byte
/// for byte), and the next edit lands.
fn a_faulted_call(what: &str, attempt: impl FnOnce(&Doc) -> Result<(), SessionError>) {
    let d = doc("fault");
    let before = held(&d.s, d.bot);
    fault_next(EngineCall::Edit, fault());
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| attempt(&d)));
    let r = match r {
        Ok(r) => r,
        Err(p) => {
            let m = p.downcast_ref::<String>().map(String::as_str);
            let m = m.or_else(|| p.downcast_ref::<&str>().copied());
            panic!(
                "row: {what}: nothing reads the faulted doc before its reload: {}",
                m.unwrap_or("(no message)")
            );
        }
    };
    let told = reloads(&d.f);
    assert!(!fault_waiting(), "control: {what}: the fault was met");
    let e = r.expect_err("control: the call met the fault");
    assert_eq!(
        code(&e),
        codes::INVARIANT.0,
        "row: {what}: the engine's error"
    );
    let after = held(&d.s, d.bot);
    d.goes_on(what, &before, 1);
    assert_eq!(told, 1, "row: {what}: the failed call reloads the doc");
    assert_eq!(
        after, before,
        "row: {what}: the doc is the one before the failed call"
    );
}

#[test]
fn an_engine_fault_in_an_edit_reloads_the_doc() {
    a_faulted_call("an edit", |d| try_ins(&d.s, d.bot, 0, "lost\n"));
}

#[test]
fn an_engine_fault_in_an_agents_write_reloads_the_doc() {
    a_faulted_call("a write on a base", |d| {
        let r = d.s.read(d.bot).unwrap();
        let t = format!("{}lost\n", r.text_by_root[0].1);
        d.s.write_base(d.bot, ROOT, r.version, &t).map(|_| ())
    });
}

#[test]
fn an_engine_fault_in_an_undo_reloads_the_doc() {
    a_faulted_call("an undo", |d| d.s.undo(d.bot, 1).map(|_| ()));
}

#[test]
fn an_engine_fault_in_a_revert_reloads_the_doc() {
    a_faulted_call("a revert", |d| {
        let v = d.s.read(d.bot).unwrap().version;
        d.s.revert(d.bot, v, false).map(|_| ())
    });
}

#[test]
fn an_engine_fault_in_a_restore_reloads_the_doc() {
    a_faulted_call("a restore", |d| {
        let vs = d.s.versions(d.own).unwrap();
        let import = vs
            .into_iter()
            .find(|v| v.reason == crate::store::VersionReason::Import)
            .expect("the import's version");
        d.s.restore(d.own, import.id).map(|_| ())
    });
}

/// A redo's: the change it takes back is undone first.
#[test]
fn an_engine_fault_in_a_redo_reloads_the_doc() {
    let d = doc("fault-redo");
    d.s.undo(d.bot, 1).unwrap();
    let before = held(&d.s, d.bot);
    assert_eq!(before.text, "keep\none\n", "control: undone");
    fault_next(EngineCall::Edit, fault());
    let r = d.s.redo(d.bot, 1);
    let told = reloads(&d.f);
    assert!(!fault_waiting(), "control: the fault was met");
    let e = r.expect_err("control: the call met the fault");
    assert_eq!(
        code(&e),
        codes::INVARIANT.0,
        "row: a redo: the engine's error"
    );
    let after = held(&d.s, d.bot);
    d.goes_on("a redo", &before, 1);
    assert_eq!(told, 1, "row: a redo: the failed call reloads the doc");
    assert_eq!(after, before, "row: a redo: the doc before it");
}

/// `path` as saved an hour ago: its stat then vouches for what a look at it read (a save within
/// the file's mtime tick is read again whatever its stat).
fn long_past(path: &std::path::Path) {
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(past).unwrap();
}

/// An outside save's: the doc is reloaded, the file isn't touched, and the save is merged by
/// the next look at the file, though its stat is the one the failed look saw.
#[test]
fn an_engine_fault_in_an_outside_save_reloads_the_doc_and_the_save_is_merged_next() {
    let d = doc("fault-save");
    let before = held(&d.s, d.bot);
    let path = d.f.file("a.md");
    let saved = format!("{}saved\n", before.text);
    fs::write(&path, &saved).unwrap();
    long_past(&path);
    fault_next(EngineCall::Edit, fault());
    let r = d.s.file_changed();
    let told = reloads(&d.f);
    assert!(!fault_waiting(), "control: the fault was met");
    let e = r.expect_err("control: the call met the fault");
    assert_eq!(code(&e), codes::INVARIANT.0, "row: the engine's error");
    assert_eq!(told, 1, "row: the failed merge reloads the doc");
    assert_eq!(held(&d.s, d.bot), before, "row: the doc before the save");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        saved,
        "row: the file is as it was saved"
    );
    let next = d.s.check_disk();
    assert!(
        matches!(next, Ok(DiskCheck::Ingested { .. })),
        "row: the next look at the file merges the save: {next:?}"
    );
    let merged = held(&d.s, d.bot);
    assert_eq!(merged.text, saved, "row: the doc holds the save");
    d.goes_on("an outside save", &merged, 1);
}

/// A stable-point record that never reached the store (the engine's own `MPCE-E580`, at the
/// next change): that change is refused and the doc reloaded, whose load writes the record the
/// store lacks; the change after it lands.
#[test]
fn a_lost_stable_record_reloads_the_doc() {
    let d = doc("fault-e580");
    let n = held(&d.s, d.bot).records.len();
    drop_next_s_record();
    edit(&d.s, d.bot, vec![ins(0, "torn\n")]);
    let before = held(&d.s, d.bot);
    assert_eq!(
        before.records.len(),
        n + 1,
        "control: the change's record is stored, its stable-point record isn't"
    );
    let r = try_ins(&d.s, d.bot, 0, "lost\n");
    let told = reloads(&d.f);
    let e = r.expect_err("control: the next change is refused");
    assert_eq!(code(&e), "MPCE-E580", "control: by the engine's check");
    let next = try_ins(&d.s, d.bot, 0, "next\n");
    assert!(
        next.is_ok(),
        "row: the edit after the refused one lands: {next:?}"
    );
    d.s.undo(d.bot, 1).unwrap();
    assert_eq!(told, 1, "row: the refused call reloads the doc");
    assert_eq!(text(&d.s, d.bot), before.text, "row: the text before it");
}

/// The state a reload for `MPCE-E580` leaves: the text, the version and the head before the
/// refused change, and the stored records with the one stable-point record they lacked.
#[test]
fn the_reload_after_a_lost_stable_record_writes_only_that_record() {
    let d = doc("fault-e580-state");
    drop_next_s_record();
    edit(&d.s, d.bot, vec![ins(0, "torn\n")]);
    let before = held(&d.s, d.bot);
    let e = try_ins(&d.s, d.bot, 0, "lost\n").expect_err("control: refused");
    assert_eq!(code(&e), "MPCE-E580", "control: by the engine's check");
    let after = held(&d.s, d.bot);
    assert_eq!(after.text, before.text, "row: the text before it");
    assert_eq!(after.version, before.version, "row: the version before it");
    assert_eq!(after.head, before.head, "row: the head before it");
    let n = before.records.len();
    assert_eq!(
        after.records.len(),
        n + 1,
        "row: one record more, the stable-point record the store lacked"
    );
    assert_eq!(
        after.records[..n],
        before.records[..],
        "row: the others byte for byte"
    );
    d.goes_on("a lost stable-point record", &after, 1);
}

/// The other refusals after which the engine's contract is a reload: the engine's other
/// fault, a store another writer changed, and a store switch left open or released with
/// another token.
#[test]
fn every_refusal_the_engine_answers_with_a_reload_reloads_the_doc() {
    let refusals = [
        (
            Refusal::WalkBoundExceeded {
                site: WalkBoundSite::StoreWriteWalk,
                spent: WorkSpent::ZERO,
            },
            codes::INVARIANT.0,
        ),
        (
            Refusal::StoreMoved {
                record: RecordIndex(1),
            },
            "MPCE-E1018",
        ),
        (Refusal::PurgeSwitchPending, "MPCE-E584"),
        (Refusal::SwitchTokenMismatch, "MPCE-E585"),
    ];
    let mut left = Vec::new();
    for (r, want) in refusals {
        let d = doc("fault-codes");
        let before = held(&d.s, d.bot);
        fault_next(EngineCall::Edit, r);
        let e = try_ins(&d.s, d.bot, 0, "lost\n").expect_err("control: refused");
        let told = reloads(&d.f);
        assert!(!fault_waiting(), "control: {want}: the refusal was met");
        assert_eq!(code(&e), want, "control: the engine's code");
        if told != 1 {
            left.push((want, told));
            continue;
        }
        assert_eq!(held(&d.s, d.bot), before, "row: {want}: the doc before it");
        d.goes_on(want, &before, 1);
    }
    assert!(
        left.is_empty(),
        "row: each refusal reloads the doc once, in the refused call: {left:?}"
    );
}

/// An ordinary refusal (here a cap: nothing taken, the doc as it was) reloads
/// nothing: no `Recovered`, the undo stack kept, the same doc, and the next edit lands.
#[test]
fn an_ordinary_refusal_reloads_nothing() {
    let d = doc("fault-ordinary");
    let before = held(&d.s, d.bot);
    let undo = d.s.undo_depths("bot").unwrap();
    assert_eq!(undo, (2, 0), "control: two changes to undo");
    fault_next(EngineCall::Edit, Refusal::SnapshotCap);
    let e = try_ins(&d.s, d.bot, 0, "lost\n").expect_err("control: refused");
    assert!(!fault_waiting(), "control: the refusal was met");
    assert_eq!(
        code(&e),
        codes::SNAPSHOT_CAP.0,
        "control: an ordinary refusal"
    );
    assert_eq!(reloads(&d.f), 0, "row: an ordinary refusal reloads nothing");
    assert_eq!(
        d.s.undo_depths("bot").unwrap(),
        undo,
        "row: the undo stack is kept"
    );
    assert_eq!(held(&d.s, d.bot), before, "row: the doc is as it was");
    d.goes_on("an ordinary refusal", &before, 0);
}

/// A purge the engine fails in: refused, the doc reloaded, nothing erased; the next edit and
/// the purge run again land.
#[test]
fn an_engine_fault_in_a_purge_reloads_the_doc() {
    let d = doc("fault-purge");
    edit(
        &d.s,
        d.bot,
        vec![Hunk {
            start: 5,
            end: 9,
            insert: String::new(),
        }],
    );
    let before = held(&d.s, d.bot);
    fault_next(EngineCall::Purge, fault());
    let r = d.s.purge(d.own, PurgeRequest::new(PurgeScope::History));
    let told = reloads(&d.f);
    assert!(!fault_waiting(), "control: the fault was met");
    let e = r.map(|_| ()).expect_err("control: the purge met the fault");
    assert_eq!(code(&e), codes::INVARIANT.0, "row: the engine's error");
    assert_eq!(told, 1, "row: the failed purge reloads the doc");
    assert_eq!(held(&d.s, d.bot), before, "row: the doc before the purge");
    let again = d.s.purge(d.own, PurgeRequest::new(PurgeScope::History));
    assert!(
        again.is_ok(),
        "row: the purge run again goes through: {:?}",
        again.err()
    );
    let before = held(&d.s, d.bot);
    d.goes_on("a purge", &before, 1);
}

/// A cut the engine fails in, the queue's and an unload's: reported, the doc reloaded at the
/// generation its store holds, and the next edit and the next cut go through.
#[test]
fn an_engine_fault_in_a_cut_reloads_the_doc() {
    use super::super::live::CutRun;
    for unload in [false, true] {
        let what = if unload { "an unload's cut" } else { "a cut" };
        let d = doc("fault-cut");
        let before = held(&d.s, d.bot);
        let cut = |s: &Session| match unload {
            true => s.unload_cut(),
            false => s.cut_now(),
        };
        fault_next(EngineCall::Cut, fault());
        let r = cut(&d.s);
        let told = reloads(&d.f);
        assert!(!fault_waiting(), "control: {what}: the fault was met");
        let CutRun::Failed { error } = r else {
            panic!("control: {what} met the fault: {r:?}")
        };
        assert_eq!(
            code(&error),
            codes::INVARIANT.0,
            "row: {what}: the engine's error"
        );
        assert_eq!(told, 1, "row: {what}: the failed cut reloads the doc");
        assert_eq!(held(&d.s, d.bot), before, "row: {what}: the doc before it");
        let again = cut(&d.s);
        assert!(
            matches!(again, CutRun::Cut { .. }),
            "row: {what}: the next one is made: {again:?}"
        );
        d.goes_on(what, &before, 1);
    }
}

/// A read the engine fails in (a blame, whose runs are the engine's): the read is refused, and
/// the next call finds the doc reloaded.
#[test]
fn an_engine_fault_in_a_read_is_reloaded_by_the_next_call() {
    let mut d = doc("fault-read");
    let before = held(&d.s, d.bot);
    let c = d.f.config.clone();
    d.f.restart(c);
    d.s = d.f.open_file(&d.k, "a.md", &OpenOptions::new());
    d.bot = d.s.join(agent("bot"), Stay::Held).unwrap().conn;
    d.f.host.events.lock().unwrap().clear();
    let opened = held(&d.s, d.bot);
    assert_eq!(opened.text, before.text, "control: the same doc");
    fault_next(EngineCall::Blame, fault());
    let e = d.s.blame(d.bot, ROOT, None).map(|_| ());
    let e = e.expect_err("control: the blame met the fault");
    assert!(!fault_waiting(), "control: the fault was met");
    assert_eq!(code(&e), codes::INVARIANT.0, "row: the engine's error");
    assert_eq!(text(&d.s, d.bot), opened.text, "control: the next call");
    assert_eq!(reloads(&d.f), 1, "row: the next call reloaded the doc");
    assert_eq!(held(&d.s, d.bot), opened, "row: the doc before the read");
    d.s.blame(d.bot, ROOT, None)
        .expect("row: the blame run again goes through");
    d.goes_on("a read", &opened, 1);
}

/// The host's keys, which it can stop giving: a load of a native doc then fails.
#[derive(Default)]
struct Switched {
    keys: Keys,
    off: std::sync::atomic::AtomicBool,
}

impl NativeKeysFor for Switched {
    fn keys(&self, doc: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let k = self.keys.keys(doc, id);
        k.filter(|_| !self.off.load(Ordering::SeqCst))
    }
}

/// A reload that fails itself closes the session: the failed call gets the engine's error,
/// each call after it one typed error saying the reload failed, and no load is tried again
/// (the host's keys are asked once). The doc opens again from its store once it loads.
#[test]
fn a_reload_that_fails_closes_the_session_with_a_typed_error() {
    let d = doc("fault-reload-fails");
    let Doc { f, k, s, bot, .. } = d;
    let before = held(&s, bot);
    drop(s);
    f.mgr.release().unwrap();
    let keys = Arc::new(Switched::default());
    let mgr = SessionManager::new(f.store.clone(), f.host.clone(), f.config.clone())
        .with_native_keys(keys.clone());
    let s = mgr.open(Arc::new(MD), &k, None).unwrap();
    let c = s.join(agent("bot"), Stay::Held).unwrap().conn;
    try_ins(&s, c, 0, "first\n").expect("control: the doc takes edits");
    f.host.events.lock().unwrap().clear();
    let asked = || keys.keys.asked.lock().unwrap().len();
    let n = asked();
    keys.off.store(true, Ordering::SeqCst);
    fault_next(EngineCall::Edit, fault());
    let e = try_ins(&s, c, 0, "lost\n").expect_err("control: the edit met the fault");
    assert_eq!(code(&e), codes::INVARIANT.0, "row: the engine's error");
    assert_eq!(asked(), n + 1, "row: one reload was tried");
    for i in 0..3 {
        let e = try_ins(&s, c, 0, "again\n").expect_err("row: the session is closed");
        assert!(
            matches!(&e, SessionError::Broken(m) if m.contains("reloading from the store failed")),
            "row: call {i} after it: the typed error: {e:?}"
        );
    }
    assert_eq!(asked(), n + 1, "row: no other reload was tried");
    assert_eq!(reloads(&f), 0, "row: no reload is reported");
    keys.off.store(false, Ordering::SeqCst);
    drop(s);
    mgr.release().unwrap();
    let mgr = manager(&f.store, &f.host, f.config.clone());
    let s = mgr.open(Arc::new(MD), &k, None).unwrap();
    let c = s.join(agent("reader"), Stay::Held).unwrap().conn;
    assert_eq!(
        text(&s, c),
        format!("first\n{}", before.text),
        "row: the doc opens again as its store holds it"
    );
}

/// The same on both engines, for a merge whose store commit failed: the save is merged by the
/// next look at the file, though its stat is the one the failed look saw.
#[test]
fn a_save_whose_merge_failed_to_commit_is_merged_by_the_next_look() {
    use crate::store::{CommitInterrupt, INTERRUPT_COMMIT};
    let mut exercised = 0;
    for col in cols() {
        let f = fx("fault-save-commit", config(true));
        let k = key("a.md");
        let path = f.file("a.md");
        fs::write(&path, "keep\n").unwrap();
        let s = f.make_file(&k, "a.md", col);
        let c = s.join(agent("bot"), Stay::Held).unwrap().conn;
        fs::write(&path, "keep\nsaved\n").unwrap();
        long_past(&path);
        INTERRUPT_COMMIT.with(|i| i.set(Some(CommitInterrupt::Before)));
        let r = s.file_changed();
        INTERRUPT_COMMIT.with(|i| i.set(None));
        assert!(r.is_err(), "control: {col:?}: the merge failed: {r:?}");
        assert_eq!(reloads(&f), 1, "control: {col:?}: the doc was reloaded");
        let next = s.check_disk();
        assert!(
            matches!(next, Ok(DiskCheck::Ingested { .. })),
            "row: {col:?}: the next look at the file merges the save: {next:?}"
        );
        assert_eq!(text(&s, c), "keep\nsaved\n", "row: {col:?}: the save");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "control: every column ran");
}

/// The same when the merged doc can't be read back after the change (an engine fault past the
/// edit, before the commit): the change goes with the doc, and the next look merges the save.
#[test]
fn an_engine_fault_reading_a_merged_save_back_reloads_the_doc() {
    let d = doc("fault-save-read");
    let before = held(&d.s, d.bot);
    let path = d.f.file("a.md");
    let saved = format!("{}saved\n", before.text);
    fs::write(&path, &saved).unwrap();
    long_past(&path);
    fault_next(EngineCall::Text, fault());
    let r = d.s.file_changed();
    let told = reloads(&d.f);
    assert!(!fault_waiting(), "control: the fault was met");
    let e = r.expect_err("control: the merge met the fault");
    assert_eq!(code(&e), codes::INVARIANT.0, "row: the engine's error");
    assert_eq!(told, 1, "row: the failed merge reloads the doc");
    assert_eq!(held(&d.s, d.bot), before, "row: the doc before the save");
    let next = d.s.check_disk();
    assert!(
        matches!(next, Ok(DiskCheck::Ingested { .. })),
        "row: the next look at the file merges the save: {next:?}"
    );
    let merged = held(&d.s, d.bot);
    assert_eq!(merged.text, saved, "row: the doc holds the save");
    d.goes_on("a save read back", &merged, 1);
}

/// `f` with every merge and change on this thread failing at its store commit, the store whole.
fn failing<R>(f: impl FnOnce() -> R) -> R {
    use crate::store::{CommitInterrupt, INTERRUPT_COMMIT};
    INTERRUPT_COMMIT.with(|i| i.set(Some(CommitInterrupt::Before)));
    let r = f();
    INTERRUPT_COMMIT.with(|i| i.set(None));
    r
}

/// A doc on `col`'s engine in a file written back (`keep`, `one`), then `save` in the file, its
/// stat vouching for it or (`fresh`) within the file's mtime tick. The agent and the owner joined
/// before the save (a join looks at the file too).
fn saved_over(col: Col, fresh: bool) -> (Fx, Arc<Session>, [ConnId; 2], PathBuf) {
    let f = fx("unmerged", config(true));
    let path = f.file("a.md");
    fs::write(&path, "keep\n").unwrap();
    let s = f.make_file(&key("a.md"), "a.md", col);
    let c = s.join(agent("bot"), Stay::Held).unwrap().conn;
    let own = s.join(person("own"), Stay::Held).unwrap().conn;
    edit(&s, c, vec![ins(5, "one\n")]);
    s.flush(c).unwrap();
    assert_eq!(disk_of(&s), DiskState::Clean, "control: written back");
    fs::write(&path, SAVE).unwrap();
    if !fresh {
        long_past(&path);
    }
    f.host.events.lock().unwrap().clear();
    (f, s, [c, own], path)
}

const SAVE: &str = "keep\none\nsaved\n";

fn disk_of(s: &Session) -> DiskState {
    s.status().unwrap().disk.expect("a doc in a file")
}

/// A merge that fails every time, on both engines, whether the file's stat vouches for what was
/// read or is too fresh to: ten looks of the stat backup reload the doc twice in all, so what a
/// member does after the second is still theirs to undo at the tenth. The file is untouched, and
/// the doc's disk state says it holds a save the doc doesn't, never `Clean`. A file event still
/// tries, and the backup doesn't after it. Once the fault is lifted: a changed file is merged at
/// the next look; and a write-back of the unchanged one merges the save first, so the file then
/// holds both.
/// Plants: `merge-retries-without-limit`, caught at "two reloads in all";
/// `save-not-read-again` at "the second look tries the merge again".
#[test]
fn a_merge_that_keeps_failing_is_tried_twice_by_the_stat_backup() {
    let mut exercised = 0;
    for (col, fresh) in cols().into_iter().flat_map(|c| [(c, false), (c, true)]) {
        for written_back in [false, true] {
            let what = format!("{col:?}, fresh {fresh}, written back {written_back}");
            let (f, s, [c, _], path) = saved_over(col, fresh);
            let first = failing(|| s.check_disk());
            assert!(
                first.is_err(),
                "control: {what}: the merge fails: {first:?}"
            );
            assert_eq!(reloads(&f), 1, "control: {what}: and reloads the doc");
            assert_eq!(disk_of(&s), DiskState::Unmerged, "row: {what}: after one");
            let second = failing(|| s.check_disk());
            assert!(
                second.is_err() && reloads(&f) == 2,
                "row: {what}: the second look tries the merge again: {second:?}"
            );
            assert_eq!(
                disk_of(&s),
                DiskState::Unmerged,
                "row: {what}: the file still holds a save the doc doesn't"
            );
            edit(&s, c, vec![ins(0, "mine\n")]);
            for look in 3..=10 {
                let r = failing(|| s.check_disk());
                assert_eq!(
                    reloads(&f),
                    2,
                    "row: {what}: two reloads in all, at look {look}: {r:?}"
                );
                assert_eq!(r, Ok(DiskCheck::Unchanged), "row: {what}: look {look}");
            }
            assert!(
                matches!(disk_of(&s), DiskState::Dirty { .. }),
                "row: {what}: never clean: {:?}",
                disk_of(&s)
            );
            let undone = s.undo(c, 1).unwrap();
            assert!(
                matches!(undone, UndoOutcome::Applied { steps: 1, .. }),
                "row: {what}: the member's undo works after the tenth look: {undone:?}"
            );
            assert_eq!(text(&s, c), "keep\none\n", "row: {what}: undone");
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                SAVE,
                "row: {what}: the file is untouched"
            );
            let event = failing(|| s.file_changed());
            assert!(event.is_err(), "row: {what}: a file event tries: {event:?}");
            assert_eq!(reloads(&f), 3, "row: {what}: a file event tries");
            assert_eq!(
                failing(|| s.check_disk()),
                Ok(DiskCheck::Unchanged),
                "row: {what}: and the backup doesn't after it"
            );
            if written_back {
                edit(&s, c, vec![ins(0, "mine\n")]);
                let failed = failing(|| s.flush(c));
                assert!(
                    failed.is_err(),
                    "control: {what}: a write-back meets the fault: {failed:?}"
                );
                assert_eq!(
                    fs::read_to_string(&path).unwrap(),
                    SAVE,
                    "row: {what}: a write-back never writes over the save"
                );
                s.flush(c).unwrap();
                let both = format!("mine\n{SAVE}");
                assert_eq!(text(&s, c), both, "row: {what}: it merges the save first");
                assert_eq!(
                    fs::read_to_string(&path).unwrap(),
                    both,
                    "row: {what}: and then writes both"
                );
            } else {
                let more = format!("{SAVE}more\n");
                fs::write(&path, &more).unwrap();
                let next = s.check_disk();
                assert!(
                    matches!(next, Ok(DiskCheck::Ingested { .. })),
                    "row: {what}: a changed file is merged at the next look: {next:?}"
                );
                assert_eq!(text(&s, c), more, "row: {what}: the doc holds it");
                s.flush(c).unwrap();
            }
            assert_eq!(disk_of(&s), DiskState::Clean, "row: {what}: in step");
            exercised += 1;
        }
    }
    assert_eq!(exercised, 4 * cols().len(), "control: every case ran");
}

/// A purge while the file holds an unmerged save: the file's text isn't taken as the synced one,
/// so the save is still merged by the next write-back, never written over.
/// Plant `purge-names-any-bytes` caught at "the save outlives the purge".
#[test]
fn a_purge_keeps_an_unmerged_save() {
    let mut exercised = 0;
    for col in cols() {
        let (_f, s, [_, own], path) = saved_over(col, false);
        let r = failing(|| {
            let _ = s.check_disk();
            let _ = s.check_disk();
            s.purge(own, PurgeRequest::new(PurgeScope::History))
        });
        assert!(r.is_ok(), "control: {col:?}: the purge runs: {:?}", r.err());
        assert_eq!(disk_of(&s), DiskState::Unmerged, "row: {col:?}: after it");
        edit(&s, own, vec![ins(0, "mine\n")]);
        s.flush(own).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("mine\n{SAVE}"),
            "row: {col:?}: the save outlives the purge"
        );
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "control: every column ran");
}

/// A purge of a doc whose file was saved as something it can't hold (not text, or mixed line
/// endings): the file's bytes aren't taken as the synced ones, so the doc stays declined and the
/// file is never written, whatever looks at it after. Red as it was: the next look took the file
/// for the synced one, the doc went on, and its next write-back went over the person's file. Plant
/// `purge-names-any-bytes` caught at "never written over".
#[test]
fn a_purge_keeps_a_file_the_doc_declined() {
    let mut exercised = 0;
    for (col, bytes) in cols()
        .into_iter()
        .flat_map(|c| [(c, &b"\xff\xfe\x00A\x00"[..]), (c, &b"a\r\nb\nc\r\n"[..])])
    {
        let what = format!("{col:?}, {bytes:?}");
        let (f, s, [c, own], path) = saved_over(col, false);
        // a change of the doc's own to write, made before the file is looked at
        edit(&s, c, vec![ins(0, "mine\n")]);
        fs::write(&path, bytes).unwrap();
        s.file_changed().unwrap();
        let declined = || matches!(disk_of(&s), DiskState::Declined(_));
        assert!(declined(), "control: {what}: {:?}", disk_of(&s));
        let r = s.purge(own, PurgeRequest::new(PurgeScope::History));
        assert!(r.is_ok(), "control: {what}: the purge runs: {:?}", r.err());
        let _ = s.file_changed();
        f.advance(10_000);
        f.mgr.tick().unwrap();
        let _ = s.flush(own);
        assert_eq!(
            fs::read(&path).unwrap(),
            bytes,
            "row: {what}: the person's file is never written over"
        );
        assert!(declined(), "row: {what}: still declined: {:?}", disk_of(&s));
        exercised += 1;
    }
    assert_eq!(exercised, 2 * cols().len(), "control: every case ran");
}

/// Grouped commits: a merge whose commit fails at the disk leaves the store waiting to be
/// reopened, and every look until then is refused (`MPC-E526`, retry). None of that uses up the
/// save's second try: with the store back, a merge that fails once is tried again by the next
/// look. Plant `rollback-keeps-the-tries` caught at "still has its second try".
#[test]
fn a_store_waiting_to_be_reopened_costs_a_save_none_of_its_tries() {
    use crate::store::power_loss::PowerLoss;
    use crate::store::{CommitDurability, StoreSettings};
    let mut exercised = 0;
    for col in cols() {
        let mut f = fx("unmerged-grouped", config(true));
        let layer = PowerLoss::default();
        let grouped = CommitDurability::grouped(1_024, 100).unwrap();
        let settings = StoreSettings::DEFAULT.with_commit_durability(grouped);
        f.mgr.release().unwrap();
        let at = f.dir.join("grouped.redb");
        f.store =
            Arc::new(DocStore::open_on_backend_for_tests(layer.clone(), at, settings).unwrap());
        f.mgr = manager(&f.store, &f.host, f.config.clone());
        let path = f.file("a.md");
        fs::write(&path, "keep\n").unwrap();
        let s = f.make_file(&key("a.md"), "a.md", col);
        s.join(agent("bot"), Stay::Held).unwrap();
        f.mgr.flush().unwrap();
        fs::write(&path, "keep\nsaved\n").unwrap();
        long_past(&path);
        // the merge's commit fails at the disk, its group's time up
        f.advance(100);
        layer.fail_next_sync();
        let failed = s.check_disk();
        assert!(
            failed
                .as_ref()
                .is_err_and(|e| e.to_string().contains("planted sync failure")),
            "control: {col:?}: the merge's commit fails at the disk: {failed:?}"
        );
        for _ in 0..3 {
            let wait = s.check_disk();
            assert!(
                wait.as_ref().is_err_and(|e| e.report().id() == "MPC-E526"),
                "control: {col:?}: the store waits to be reopened: {wait:?}"
            );
        }
        f.mgr.tick().unwrap();
        // back: every connection left with the rollback, and the next join's look meets a fault
        f.host.events.lock().unwrap().clear();
        let c = failing(|| s.join(agent("bot"), Stay::Held)).unwrap().conn;
        assert_eq!(reloads(&f), 1, "control: {col:?}: one failed merge");
        assert_eq!(disk_of(&s), DiskState::Unmerged, "control: {col:?}");
        assert_eq!(text(&s, c), "keep\n", "control: {col:?}: not merged");
        let next = s.check_disk();
        assert!(
            matches!(next, Ok(DiskCheck::Ingested { .. })),
            "row: {col:?}: the save still has its second try: {next:?}"
        );
        assert_eq!(text(&s, c), "keep\nsaved\n", "row: {col:?}: merged");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "control: every column ran");
}

/// A doc with changes of its own to write, over a save whose merge fails every time, on both
/// engines, the file's stat vouching for what was read or too fresh to, with members (the stat
/// backup looks too) or with nobody in it: of twelve ticks, each with the write-back due, the
/// backup tries twice and the write-back twice, each try reloading the doc, and the rest leave
/// the file alone and report nothing. So what a member does after the last try is still theirs to
/// undo. The doc says `Dirty` throughout, the file is untouched, and a tick with the fault gone
/// leaves it so. A file event still tries. Then a flush merges the save and writes both; or the
/// file changes, and the next tick does.
/// Plants: `write-back-retries-without-limit`, and the backup's `merge-retries-without-limit`,
/// each caught at "in all, after tick".
#[test]
fn a_tick_tries_a_failing_merge_twice_before_its_write_back() {
    let mut exercised = 0;
    let arms = cols().into_iter().flat_map(|c| {
        [(false, true), (true, true), (false, false), (true, false)].map(|(x, y)| (c, x, y))
    });
    for (col, fresh, present) in arms {
        for flushed in [false, true] {
            let what = format!("{col:?}, fresh {fresh}, present {present}, flushed {flushed}");
            let (f, s, [c, own], path) = saved_over(col, fresh);
            edit(&s, c, vec![ins(0, "mine\n")]);
            if !present {
                s.leave(c).unwrap();
                s.leave(own).unwrap();
            }
            let tries = if present { 4 } else { 2 };
            for tick in 1..=12 {
                f.advance(5_000);
                let rep = failing(|| f.mgr.tick()).unwrap();
                assert_eq!(
                    reloads(&f),
                    tries.min(tick),
                    "row: {what}: {tries} reloads in all, after tick {tick}"
                );
                assert_eq!(
                    (rep.errors.len(), rep.written.len()),
                    (usize::from(tick <= tries), 0),
                    "row: {what}: each try is reported, and nothing written, at tick {tick}"
                );
                assert!(
                    matches!(disk_of(&s), DiskState::Dirty { .. }),
                    "row: {what}: the doc has changes to write: {:?}",
                    disk_of(&s)
                );
                assert_eq!(
                    fs::read_to_string(&path).unwrap(),
                    SAVE,
                    "row: {what}: the file is untouched"
                );
                if present && tick == tries {
                    edit(&s, c, vec![ins(0, "more\n")]);
                }
            }
            if present {
                let undone = s.undo(c, 1).unwrap();
                assert!(
                    matches!(undone, UndoOutcome::Applied { steps: 1, .. }),
                    "row: {what}: the member's undo works after the last tick: {undone:?}"
                );
            }
            // the fault is gone: the kit leaves the file alone all the same
            f.advance(5_000);
            f.mgr.tick().unwrap();
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                SAVE,
                "row: {what}: never written over"
            );
            let event = failing(|| s.file_changed());
            assert!(event.is_err(), "row: {what}: a file event tries: {event:?}");
            assert_eq!(reloads(&f), tries + 1, "row: {what}: a file event tries");
            let c = s.join(agent("late"), Stay::Held).unwrap().conn;
            assert_eq!(
                text(&s, c),
                "mine\nkeep\none\n",
                "row: {what}: the doc keeps the person's changes"
            );
            let want = if flushed {
                s.flush(c).unwrap();
                format!("mine\n{SAVE}")
            } else {
                fs::write(&path, format!("{SAVE}later\n")).unwrap();
                f.advance(5_000);
                f.mgr.tick().unwrap();
                format!("mine\n{SAVE}later\n")
            };
            assert_eq!(text(&s, c), want, "row: {what}: the save is merged");
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                want,
                "row: {what}: and the file holds both"
            );
            assert_eq!(disk_of(&s), DiskState::Clean, "row: {what}: in step");
            exercised += 1;
        }
    }
    assert_eq!(exercised, 8 * cols().len(), "control: every case ran");
}

/// The doc leaves memory with changes the file never got and a save whose merge still fails: by
/// an idle unload, the host's release, or the host's close of the doc with its members in it. Its
/// last write-back tries the merge once and writes nothing: the file holds the save, the store
/// the person's changes. The next open gets in either way. It merges the save, and the next tick
/// writes both; or, the merge still failing, the doc opens as its store holds it, says it has
/// changes to write and a save the file holds, and leaves the file alone, until a flush merges the
/// save and writes both. Plants: `open-refuses-an-unmerged-save` (as it was) caught at "the open
/// gets in", `write-back-over-a-failed-merge` at "nothing is written over the save".
#[test]
fn a_doc_that_leaves_memory_keeps_an_unmerged_save_for_the_next_open() {
    let mut exercised = 0;
    let ways = ["unload", "release", "close"];
    for (col, way) in cols().into_iter().flat_map(|c| ways.map(|w| (c, w))) {
        for still_fails in [false, true] {
            let what = format!("{col:?}, {way}, still fails {still_fails}");
            let (mut f, s, [c, own], path) = saved_over(col, false);
            let k = key("a.md");
            edit(&s, c, vec![ins(0, "mine\n")]);
            if way != "close" {
                s.leave(c).unwrap();
                s.leave(own).unwrap();
                drop(s);
            }
            let file = || fs::read_to_string(&path).unwrap();
            match way {
                "unload" => {
                    f.advance(f.config.idle_unload_ms);
                    let gone = failing(|| f.mgr.unload_idle()).unwrap();
                    assert_eq!(gone, 1, "control: {what}: the doc was unloaded");
                }
                "release" => {
                    failing(|| f.mgr.release()).unwrap();
                    let c = f.config.clone();
                    f.restart(c);
                }
                _ => {
                    let closed = failing(|| f.mgr.close(&k, "row")).unwrap();
                    assert!(closed, "control: {what}: the doc was closed");
                }
            }
            assert_eq!(reloads(&f), 1, "control: {what}: the merge was tried once");
            assert_eq!(
                file(),
                SAVE,
                "row: {what}: nothing is written over the save"
            );
            let both = format!("mine\n{SAVE}");
            let open = || {
                let root = f.dir.join("ws");
                f.mgr
                    .open_file_with(Arc::new(MD), &k, &path, &root, &OpenOptions::new())
                    .unwrap_or_else(|e| panic!("row: {what}: the open gets in: {e}"))
            };
            if still_fails {
                let s = failing(open);
                assert!(
                    matches!(disk_of(&s), DiskState::Dirty { .. }),
                    "row: {what}: the opened doc has changes to write: {:?}",
                    disk_of(&s)
                );
                assert_eq!(file(), SAVE, "row: {what}: untouched by the open");
                // (the join looks at the file too)
                let c = failing(|| s.join(agent("late"), Stay::Held)).unwrap().conn;
                assert_eq!(
                    text(&s, c),
                    "mine\nkeep\none\n",
                    "row: {what}: the store kept the person's changes"
                );
                assert_eq!(file(), SAVE, "row: {what}: untouched by the join");
                s.flush(c).unwrap();
                assert_eq!(text(&s, c), both, "row: {what}: a flush merges the save");
            } else {
                let s = open();
                let c = s.join(agent("late"), Stay::Held).unwrap().conn;
                assert_eq!(text(&s, c), both, "row: {what}: the open merges the save");
                f.advance(5_000);
                f.mgr.tick().unwrap();
            }
            assert_eq!(file(), both, "row: {what}: the file holds both");
            exercised += 1;
        }
    }
    assert_eq!(exercised, 6 * cols().len(), "control: every case ran");
}

/// What the status says of a save the doc doesn't hold: since when, and whether the kit stopped.
fn unmerged_of(s: &Session) -> Option<(u64, bool)> {
    let u = s.status().unwrap().unmerged_save;
    u.map(|u| (u.since_ms, u.left_alone))
}

/// The host is told of a save the doc doesn't hold, on both engines, of a doc with changes of its
/// own to write (`Dirty`) and of one with none (`Unmerged`): from the first failed merge the status
/// says since when, and from the last try the kit makes by itself that it stopped, which an event
/// says too, once, however often a file event fails after it. A file changed to another save that
/// fails is tried again and told once again, the `since` still the first one's. A merge that goes
/// through clears it. Plants: `unmerged-save-hidden-by-dirty` caught at "since the first failure",
/// `left-alone-told-every-time` at "told once".
#[test]
fn the_host_is_told_of_an_unmerged_save_and_once_that_the_kit_stopped() {
    let mut exercised = 0;
    for (col, dirty) in cols().into_iter().flat_map(|c| [(c, true), (c, false)]) {
        let what = format!("{col:?}, dirty {dirty}");
        let (f, s, [c, _], path) = saved_over(col, false);
        if dirty {
            edit(&s, c, vec![ins(0, "mine\n")]);
        }
        assert_eq!(unmerged_of(&s), None, "control: {what}: not met yet");
        let told = || {
            let ev = f.host.events.lock().unwrap();
            ev.iter()
                .filter_map(|e| match e {
                    AuditEvent::SaveLeftUnmerged {
                        key,
                        since_ms,
                        tries,
                    } => Some((key.clone(), *since_ms, *tries)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let tries = if dirty { 4 } else { 2 };
        let since = f.host.now_ms() + 5_000;
        let mut want = Vec::new();
        for save in 1..=2 {
            if save == 2 {
                fs::write(&path, format!("{SAVE}other\n")).unwrap();
                long_past(&path);
            }
            for tick in 1..=8 {
                f.advance(5_000);
                let _ = failing(|| f.mgr.tick()).unwrap();
                assert_eq!(
                    unmerged_of(&s),
                    Some((since, tick >= tries)),
                    "row: {what}: since the first failure, and stopped or not, save {save}, tick \
                     {tick}"
                );
                if tick == tries {
                    want.push((key("a.md"), since, tries));
                }
                assert_eq!(told(), want, "row: {what}: told once, at the last try");
            }
            let event = failing(|| s.file_changed());
            assert!(event.is_err(), "control: {what}: a file event fails too");
            assert_eq!(told(), want, "row: {what}: told once, whatever fails after");
        }
        assert_eq!(
            matches!(disk_of(&s), DiskState::Dirty { .. }),
            dirty,
            "control: {what}: {:?}",
            disk_of(&s)
        );
        s.flush(c).unwrap();
        assert_eq!(unmerged_of(&s), None, "row: {what}: merged");
        assert_eq!(disk_of(&s), DiskState::Clean, "row: {what}: in step");
        exercised += 1;
    }
    assert_eq!(exercised, 2 * cols().len(), "control: every case ran");
}

/// A doc with no changes of its own opens over a save that can't be merged too: `Unmerged`, the
/// file untouched; and one whose file can't be decoded opens as before, declined.
#[test]
fn a_clean_doc_opens_over_a_save_that_cant_be_merged() {
    let mut exercised = 0;
    for col in cols() {
        let (mut f, s, _, path) = saved_over(col, false);
        drop(s);
        let c = f.config.clone();
        // (the save was never looked at: the release finds nothing to write)
        f.restart(c.clone());
        let open = |f: &Fx| f.open_file(&key("a.md"), "a.md", &OpenOptions::new());
        let s = failing(|| open(&f));
        assert_eq!(disk_of(&s), DiskState::Unmerged, "row: {col:?}");
        assert!(unmerged_of(&s).is_some(), "row: {col:?}: the host is told");
        assert_eq!(fs::read_to_string(&path).unwrap(), SAVE, "row: {col:?}");
        drop(s);
        fs::write(&path, [0xff, 0xfe, 0x00, 0x41]).unwrap();
        f.restart(c);
        let s = failing(|| open(&f));
        assert!(
            matches!(disk_of(&s), DiskState::Declined(_)),
            "row: {col:?}: {:?}",
            disk_of(&s)
        );
        assert_eq!(unmerged_of(&s), None, "row: {col:?}: no save to merge");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "control: every column ran");
}
