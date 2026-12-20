//! Whether one change is on disk (`store/group.rs`: [`SessionManager::marked`],
//! [`SessionManager::commit_state`]), and a read with the mark that covers it
//! ([`DocStore::begin_read_marked`]), over a store whose grouped commit fails at the disk
//! (`store/power_loss.rs`). After such a failure the reopened store is all on disk, so its count
//! of durable commits takes in the ones the failure lost: the count alone says they are safe.
//!
//! Where another thread must act at one point of a call, the calling thread stops there
//! (`store::steps`) and the other runs to its end: no timing decides a row.
//!
//! Plants (`MPC_BETA_PLANT`), each run alone: `mark-ignores-the-epoch` (the position alone),
//! `mark-read-after-the-change` (the counts read once the call returned), `read-and-mark-apart`
//! (the read begun with no turn held), `reopen-counts-late` (the reopened store takes
//! transactions before it is counted), `durable-ignores-the-epoch` (`EditResult::durable` from
//! the counts alone). The last two are the kit as it was.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::channel;

use super::*;
use crate::store::power_loss::PowerLoss;
use crate::store::{steps, CommitMark, CommitState, Step};

/// A grouped store (1,024 changes, 100 ms) on the power-loss layer.
struct Fx {
    d: PathBuf,
    layer: PowerLoss,
    h: Arc<H>,
    store: Arc<DocStore>,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.d);
    }
}

fn settings() -> StoreSettings {
    grouped_as(1024, 100)
}

fn open(layer: PowerLoss, d: &Path) -> Arc<DocStore> {
    Arc::new(DocStore::open_on_backend_for_tests(layer, d.join("docs.redb"), settings()).unwrap())
}

fn fx(tag: &str) -> Fx {
    let d = dir(tag);
    let layer = PowerLoss::default();
    let store = open(layer.clone(), &d);
    Fx {
        h: host(1_000_000),
        layer,
        store,
        d,
    }
}

/// One more commit on `store`, of a row of its own, by no doc.
const ROW: redb::TableDefinition<&str, u64> = redb::TableDefinition::new("commit_marks_row");

fn put(store: &DocStore, n: u64) {
    let w = store.begin_write(crate::store::KIT).unwrap();
    w.open_table(ROW).unwrap().insert("n", n).unwrap();
    w.commit().unwrap();
}

fn got(r: &redb::ReadTransaction) -> u64 {
    let t = r.open_table(ROW).unwrap();
    let n = t.get("n").unwrap().expect("a row was put").value();
    n
}

/// The waiting group's commit fails at the disk, and the store is reopened at what it holds: the
/// first half of the manager's rollback, which then reloads each doc
/// ([`Session::reload_rolled_back`]), waiting for the call that holds it.
fn lose_the_group(store: &DocStore, layer: &PowerLoss) {
    layer.fail_next_sync();
    let failed = store.flush();
    assert!(failed.is_err(), "control: the group's commit failed");
    store.reopen_in_place().unwrap();
}

fn join(s: &Session) -> ConnId {
    s.join(
        Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "tab"),
        Stay::Held,
    )
    .unwrap()
    .conn
}

/// On each engine: a change on disk before the failure says `OnDisk`; one whose group was lost
/// says `Waiting`, then `Lost` from the failure on, though the store's count of durable commits
/// then takes it in; one made after the reopen says `Waiting`, then `OnDisk` after a flush. A
/// second failure moves none of these answers. A released manager answers `Released` and runs
/// nothing. Plant `mark-ignores-the-epoch` caught at "the lost change after the reopen".
#[test]
fn a_change_lost_at_the_disk_says_lost() {
    use std::sync::atomic::Ordering::SeqCst;
    let mut exercised = 0;
    for (k, opts) in docs() {
        let f = fx("marks");
        let m = manager(&f.store, &f.h);
        let (s, c) = make_one(&m, &f.store, &k, &opts);
        let at = |mark| m.commit_state(mark).unwrap();
        // the doc's first change raises its seq floor, so its commit waits for the disk
        let (r, kept) = m.marked(|| append(&s, c, "kept")).unwrap();
        assert!(r.durable, "control: {k:?}: the first change is durable");
        assert_eq!(at(kept), CommitState::OnDisk, "row: {k:?}: the kept change");
        let (r, lost) = m.marked(|| append(&s, c, "lost")).unwrap();
        assert!(!r.durable, "control: {k:?}: the second change waits");
        assert_eq!(at(lost), CommitState::Waiting, "row: {k:?}: it says so");
        assert!(
            m.durable_through().unwrap() < lost.commit,
            "control: {k:?}: the count doesn't hold it yet"
        );
        f.h.now.fetch_add(100, SeqCst);
        f.layer.fail_next_sync();
        let failed = try_append(&s, c, "failed");
        assert!(failed.is_err(), "control: {k:?}: the group's commit failed");
        let failing = at(lost);
        m.tick().unwrap();
        assert!(
            m.durable_through().unwrap() >= lost.commit,
            "control: {k:?}: the reopened store counts the lost change as durable"
        );
        assert_eq!(
            at(lost),
            CommitState::Lost,
            "row: {k:?}: the lost change after the reopen"
        );
        assert_eq!(
            failing,
            CommitState::Lost,
            "row: {k:?}: from the failure on"
        );
        assert_eq!(at(kept), CommitState::OnDisk, "row: {k:?}: the kept change");
        let c = join(&s);
        assert_eq!(
            s.read(c).unwrap().text_by_root[0].1,
            "start\nkept\n",
            "control: {k:?}: the change is lost, the kept one kept"
        );
        // past the lost versions the first change raises the floor again; the next waits
        append(&s, c, "next");
        let (r, later) = m.marked(|| append(&s, c, "later")).unwrap();
        assert!(!r.durable, "control: {k:?}: a later change waits");
        assert_eq!(at(later), CommitState::Waiting, "row: {k:?}: it says so");
        m.flush().unwrap();
        assert_eq!(at(later), CommitState::OnDisk, "row: {k:?}: after a flush");
        let (_, again) = m.marked(|| append(&s, c, "again")).unwrap();
        assert_eq!(at(again), CommitState::Waiting, "control: {k:?}");
        f.layer.fail_next_sync();
        assert!(m.flush().is_err(), "control: {k:?}: a second failure");
        m.tick().unwrap();
        let all = [kept, lost, later, again].map(at);
        assert_eq!(
            all,
            [
                CommitState::OnDisk,
                CommitState::Lost,
                CommitState::OnDisk,
                CommitState::Lost
            ],
            "row: {k:?}: after a second failure"
        );
        let c = join(&s);
        assert_eq!(
            s.read(c).unwrap().text_by_root[0].1,
            "start\nkept\nnext\nlater\n",
            "control: {k:?}: the doc holds what the marks say"
        );
        m.release().unwrap();
        let mut ran = false;
        let refused = m.marked(|| ran = true);
        assert!(
            matches!(refused, Err(SessionError::Released)) && !ran,
            "row: {k:?}: a released manager runs nothing"
        );
        assert!(
            matches!(m.commit_state(kept), Err(SessionError::Released)),
            "row: {k:?}: and answers nothing"
        );
        exercised += 1;
    }
    assert_eq!(exercised, docs().len(), "control: every engine ran");
}

/// A blob doc's version says the same: its verb's commit is the mark's.
#[test]
fn a_blob_docs_version_lost_at_the_disk_says_lost() {
    let f = fx("marks-blob");
    let m = blob_manager(&f.d, &f.store, &f.h);
    let mut bytes = IDX.as_bytes();
    let k = key("a.idx");
    let s = m.open_blob(ix_pack(), &k, Some(&mut bytes)).unwrap();
    let bot = blob_join(&s, "bot", ParticipantKind::Agent);
    f.store.flush().unwrap();
    let set = |note: &str| {
        indexed(&s);
        let call = || blob_call(&s, bot, &["part", "set", "@n:3", "note", note]);
        let ((err, ..), mark) = m.marked(call).unwrap();
        assert_eq!(err, None, "control: the verb lands");
        mark
    };
    let kept = set("a");
    m.flush().unwrap();
    let lost = set("b");
    let states = [kept, lost].map(|x| m.commit_state(x).unwrap());
    assert_eq!(
        states,
        [CommitState::OnDisk, CommitState::Waiting],
        "row: one version on disk, one waiting"
    );
    f.layer.fail_next_sync();
    assert!(m.flush().is_err(), "control: the group's commit failed");
    m.tick().unwrap();
    let states = [kept, lost].map(|x| m.commit_state(x).unwrap());
    assert_eq!(
        states,
        [CommitState::OnDisk, CommitState::Lost],
        "row: after the reopen"
    );
    m.release().unwrap();
}

/// The mark is the change's own, whatever another thread does between its commit and the
/// call's return: there, in one arm, the group fails at the disk and the store is reopened (the
/// change is lost: the counts read after the call say it is on disk); in the other, the change is
/// on disk and another thread's commit, made there and waiting, is lost later (the change is
/// kept: the counts read after the call name the other's commit, which is lost). A change that
/// commits nothing gets the mark of everything it could have read. Plant
/// `mark-read-after-the-change` caught at "the change's own mark".
#[test]
fn a_mark_is_the_changes_own_whatever_other_threads_do() {
    use std::sync::atomic::Ordering::SeqCst;
    for (arm, want) in [
        (
            "the group is lost before the call returns",
            CommitState::Lost,
        ),
        ("another's commit is lost later", CommitState::OnDisk),
    ] {
        let lost = want == CommitState::Lost;
        let f = fx("marks-own");
        let m = manager(&f.store, &f.h);
        let (s, c) = make_one(&m, &f.store, &key("o.md"), &OpenOptions::new());
        append(&s, c, "first");
        append(&s, c, "waits");
        if !lost {
            // the group's time is up: the change's commit waits for the disk
            f.h.now.fetch_add(100, SeqCst);
        }
        let (store, layer) = (f.store.clone(), f.layer.clone());
        steps::at(Step::Counted, move || {
            let other = std::thread::spawn(move || match lost {
                true => lose_the_group(&store, &layer),
                false => put(&store, 1),
            });
            other.join().unwrap();
        });
        let (r, mark) = m.marked(|| append(&s, c, "mine")).unwrap();
        assert!(steps::ran(), "control: {arm}: the other thread was there");
        assert_eq!(r.lines_added, 1, "control: {arm}: the change landed");
        if !lost {
            assert!(
                f.store.durable_through() < f.store.commits(),
                "control: {arm}: the other's commit waits"
            );
            lose_the_group(&f.store, &f.layer);
        }
        assert_eq!(
            f.store.commit_state(mark),
            want,
            "row: {arm}: the change's own mark"
        );
        // no commit: everything the call could have read
        let (_, all) = f.store.marked(|| ());
        assert_eq!(all.commit, f.store.commits(), "row: {arm}: no commit made");
        assert_eq!(
            f.store.commit_state(all),
            CommitState::OnDisk,
            "row: {arm}: the reopened store is all on disk"
        );
        s.reload_rolled_back();
        m.release().unwrap();
    }
}

/// A change whose group is lost between its commit and the call's return: its result never says
/// `durable`, though nothing waits in the reopened store. Plant `durable-ignores-the-epoch` (as
/// it was) caught at "not said durable".
#[test]
fn a_change_lost_before_its_call_returns_is_not_said_durable() {
    let mut exercised = 0;
    for (k, opts) in docs() {
        let f = fx("marks-durable");
        let m = manager(&f.store, &f.h);
        let (s, c) = make_one(&m, &f.store, &k, &opts);
        append(&s, c, "kept");
        let (store, layer) = (f.store.clone(), f.layer.clone());
        steps::at(Step::Counted, move || {
            let other = std::thread::spawn(move || lose_the_group(&store, &layer));
            other.join().unwrap();
        });
        let r = append(&s, c, "lost");
        assert!(steps::ran(), "control: {k:?}: the group was lost there");
        assert!(!r.durable, "row: {k:?}: a lost change is not said durable");
        s.reload_rolled_back();
        let c = join(&s);
        assert_eq!(
            s.read(c).unwrap().text_by_root[0].1,
            "start\nkept\n",
            "control: {k:?}: it was lost"
        );
        m.release().unwrap();
        exercised += 1;
    }
    assert_eq!(exercised, docs().len(), "control: every engine ran");
}

/// A read and the mark that covers it, two threads: a writer stops where its commit is made,
/// readable and not yet counted, until the reader has its read or waits for the writer's turn.
/// The read sees the commit, so the mark names it; and once the commit is lost, the mark says
/// so. Plant `read-and-mark-apart` caught at "covers what the read sees" (the mark is one
/// commit short).
#[test]
fn a_read_and_its_mark_are_taken_together() {
    let f = fx("marks-read");
    put(&f.store, 1);
    f.store.flush().unwrap();
    let (made, at_made) = channel();
    let read = Arc::new(AtomicBool::new(false));
    let writer = {
        let (store, read) = (f.store.clone(), read.clone());
        std::thread::spawn(move || {
            let held = store.clone();
            steps::at(Step::Applied, move || {
                made.send(()).unwrap();
                while !read.load(Ordering::SeqCst) && held.turn_waiters_for_tests() == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            });
            store.marked(|| put(&store, 2)).1
        })
    };
    at_made.recv().unwrap();
    let (r, mark) = f.store.begin_read_marked().unwrap();
    read.store(true, Ordering::SeqCst);
    let seen = got(&r);
    drop(r);
    let wrote: CommitMark = writer.join().unwrap();
    assert_eq!(seen, 2, "control: the read sees the writer's commit");
    assert_eq!(mark, wrote, "row: the mark covers what the read sees");
    assert_eq!(
        f.store.commit_state(mark),
        CommitState::Waiting,
        "row: the read isn't all on disk"
    );
    lose_the_group(&f.store, &f.layer);
    assert_eq!(
        f.store.commit_state(mark),
        CommitState::Lost,
        "row: what the read saw was lost"
    );
    let (r, mark) = f.store.begin_read_marked().unwrap();
    assert_eq!(got(&r), 1, "control: the reopened store");
    assert_eq!(
        (mark.epoch, f.store.commit_state(mark)),
        (1, CommitState::OnDisk),
        "row: a read of the reopened store is all on disk"
    );
}

/// A write that found the store whole just before a commit failed, and begins once the store is
/// reopened: its commit waits for the disk like any other, so it says `Waiting` and the next
/// flush puts it on disk. Plant `reopen-counts-late` (as it was: the reopened store takes
/// transactions before it is counted, so the commit is taken for one the reopen found on disk,
/// and no flush ever writes it) caught at "waits for the disk".
#[test]
fn a_commit_made_as_the_store_reopens_waits_for_the_disk() {
    let f = fx("marks-reopen");
    put(&f.store, 1);
    f.store.flush().unwrap();
    put(&f.store, 2);
    let (checked, at_checked) = channel();
    let (go, gone) = channel();
    let (done, at_done) = channel();
    let writer = {
        let store = f.store.clone();
        std::thread::spawn(move || {
            steps::at(Step::Checked, move || {
                checked.send(()).unwrap();
                gone.recv().unwrap();
            });
            let mark = store.marked(|| put(&store, 3)).1;
            done.send(()).unwrap();
            mark
        })
    };
    at_checked.recv().unwrap();
    steps::at(Step::Reopened, move || {
        go.send(()).unwrap();
        at_done.recv().unwrap();
    });
    lose_the_group(&f.store, &f.layer);
    assert!(steps::ran(), "control: the writer ran as it reopened");
    let mark = writer.join().unwrap();
    assert_eq!(
        (mark.epoch, f.store.commit_state(mark)),
        (1, CommitState::Waiting),
        "row: the commit waits for the disk"
    );
    f.store.flush().unwrap();
    assert_eq!(
        f.store.commit_state(mark),
        CommitState::OnDisk,
        "row: the flush puts it there"
    );
    let again = open(PowerLoss::from_image(f.layer.lose_power(0, true)), &f.d);
    let r = again.begin_read().unwrap();
    assert_eq!(got(&r), 3, "row: a power loss keeps it");
}
