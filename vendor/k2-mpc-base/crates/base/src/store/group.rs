//! Grouped commits ([`super::CommitDurability::Grouped`]): which commits wait for the disk.
//!
//! At [`super::CommitDurability::Immediate`] (the default) every commit waits for the disk, as
//! it always has: nothing here changes what such a store writes. A commit that fails at the
//! disk is recorded and recovered from at either durability (below).
//!
//! Grouped, a commit is made without waiting for the disk (applied, visible to every reader
//! and placed in the store's one order of commits), and the group of such commits is made
//! durable by one commit that waits: the group's last, whichever comes first of
//! - the commit that would put the group past `max_changes` commits;
//! - the first commit, or the first [`super::DocStore::tick_group`], `max_ms` or more after the
//!   group's first commit, on the host's clock ([`super::DocStore::set_clock`]; without one,
//!   only the count and the barriers bound a group);
//! - a barrier: a commit something outside the store depends on (the write-back's record
//!   before the file is written, a cut, a delete, a purge, a demotion or promotion, the commit a
//!   file of the blob store is removed after), made by
//!   [`super::DocStore::begin_write_durable`], and [`super::DocStore::flush`] (an unload, a
//!   close, a release, the store's own close).
//!
//! The store library keeps a commit that didn't wait only until a later commit that waits:
//! an abrupt stop or a power loss reopens the store at its last durable commit, a prefix of
//! the commits, never a torn one.
//!
//! **A change of the setting, live** ([`super::DocStore::set_commit_durability`]): one commit
//! that waits for the disk, as a flush, so the group waiting is durable first; the new setting
//! takes effect once it committed, before any other transaction begins (each holds the store's
//! commit gate from its begin to its commit, and the change holds it through its own commit),
//! so no commit is made under two settings. From `Immediate` the next commit starts a group;
//! to `Immediate` every later commit waits for the disk; a group's new bounds count from the
//! next commit.
//!
//! **A failed commit, at either durability.** When a write fails at the disk (at its commit, or
//! in its body: a file that can't grow; or the store library refuses every call after an
//! earlier failure), the store library refuses every later write on that open of the file, and
//! every read it can't answer from its cache. So the store records it
//! ([`super::DocStore::rollback_pending`]) and refuses every transaction from then on until the
//! session manager reopens it at its durable prefix and reloads every live doc from it
//! ([`crate::session::SessionManager::tick`], [`crate::session::SessionManager::flush`]).
//! Grouped, the commits not yet durable are gone from the disk while live docs still hold them:
//! as after an abrupt stop, inside the process. At `Immediate` nothing acknowledged is lost, but
//! the doc the write failed on holds its change in memory until that reload (nobody reads it
//! meanwhile), and without the reopen every later write would fail for as long as the process
//! lives (before v0.29.1 only a grouped store was reopened). While the disk still refuses the
//! reopen, each tick tries it again.
//!
//! **The rollback epoch** ([`super::DocStore::rollback_epoch`]). The reopen and the reloads
//! are not one step: the store takes transactions again once it is reopened, before the session
//! manager has reloaded every live doc. A doc not yet reloaded still holds what the store lost,
//! and a change made on it then would commit on top of a store that has dropped what the
//! change was made on. So each failure moves the store's epoch on, each live doc remembers the
//! epoch it was loaded at, and a doc whose epoch is behind the store's is refused (`MPC-E526`,
//! retry) until its reload, the store reopened or not.
//!
//! **Is a change on disk?** ([`super::DocStore::marked`], [`super::DocStore::commit_state`]).
//! The counts alone can't say after a failure: the reopened store is all on disk, so
//! [`super::DocStore::durable_through`] then takes in the commits the failure lost. A change's
//! [`CommitMark`] is the epoch and the position its commit was made at, noted in the same step
//! that counts it, so neither another thread's commit nor a rollback comes between them; and
//! each epoch keeps how far it got on disk before it ended. The counts, the epoch and those
//! ends change together, under the group's lock.
//!
//! **A read with its mark** ([`super::DocStore::begin_read_marked`]). A commit is readable just
//! before it is counted. Both happen in the writer's turn, so a read begun holding that turn
//! sees exactly the commits counted.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, Weak};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::CommitDurability;

/// The host's clock, ms ([`super::DocStore::set_clock`]).
pub(crate) type Clock = dyn Fn() -> u64 + Send + Sync;

/// A place in the store's one order of commits ([`super::DocStore::marked`]): what a host keeps
/// for a change, to ask later whether it is on disk ([`super::DocStore::commit_state`]). Good
/// for the store's open it was taken in, never for a later one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CommitMark {
    /// The rollback epoch: how many times a grouped commit had failed at the disk since the
    /// store was opened. Each failure loses the commits not yet durable then.
    pub epoch: u64,
    /// The commit, of [`super::DocStore::commits`].
    pub commit: u64,
}

/// Where the commit a [`CommitMark`] names stands ([`super::DocStore::commit_state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CommitState {
    /// On disk: an abrupt stop or a power loss keeps it. It stays so.
    OnDisk,
    /// Made, and not yet on disk: its group is waiting. It becomes [`CommitState::OnDisk`] with
    /// its group, or [`CommitState::Lost`] if the group's commit fails at the disk.
    Waiting,
    /// Not kept: a commit failed at the disk before this one was on it, and the store went
    /// back to what was. It stays so. Read the doc before making the change again: a disk that
    /// reported a failure may still have kept the write.
    Lost,
}

/// The commits not yet durable, and what each ended epoch kept.
#[derive(Debug, Default)]
struct Group {
    /// How many.
    pending: u32,
    /// When the first was made (the host's clock), if a clock was there.
    first_ms: Option<u64>,
    /// The epochs that ended, in order: the last of a run of them, and the commits on disk when
    /// each of the run ended (a run: failures with no commit made durable between them).
    ended: Vec<(u64, u64)>,
    /// The threads inside [`super::DocStore::marked`], and the last commit each made there.
    marking: Vec<(ThreadId, Option<CommitMark>)>,
}

impl Group {
    /// No commit waits.
    fn empty(&mut self) {
        self.pending = 0;
        self.first_ms = None;
    }

    /// Where a commit of an epoch that ended stands: on disk by then, or lost.
    fn ended(&self, mark: CommitMark) -> CommitState {
        let at = self.ended.partition_point(|(last, _)| *last < mark.epoch);
        match self.ended.get(at) {
            Some((_, durable)) if mark.commit <= *durable => CommitState::OnDisk,
            _ => CommitState::Lost,
        }
    }

    /// The commit at `mark`, made by the calling thread, noted for each [`super::DocStore::marked`]
    /// it is inside. One noted before a rollback that lost it stays: the change is not whole.
    fn note(&mut self, mark: CommitMark) {
        if self.marking.is_empty() {
            return;
        }
        let me = std::thread::current().id();
        for i in 0..self.marking.len() {
            let (thread, last) = self.marking[i];
            let lost =
                last.is_some_and(|l| l.epoch < mark.epoch && self.ended(l) == CommitState::Lost);
            if thread == me && !lost {
                self.marking[i].1 = Some(mark);
            }
        }
    }
}

/// A thread inside [`super::DocStore::marked`], until this drops, however the change ended.
pub(super) struct Marking<'a> {
    count: &'a Commits,
    /// The epoch it began in.
    epoch: u64,
}

impl Marking<'_> {
    /// The epoch it began in.
    pub(super) fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The last commit the thread made since.
    pub(super) fn last(&self) -> Option<CommitMark> {
        let g = self.count.group_lock();
        let me = std::thread::current().id();
        g.marking.iter().rev().find(|(t, _)| *t == me)?.1
    }
}

impl Drop for Marking<'_> {
    fn drop(&mut self) {
        let mut g = self.count.group_lock();
        let me = std::thread::current().id();
        if let Some(i) = g.marking.iter().rposition(|(t, _)| *t == me) {
            g.marking.remove(i);
        }
    }
}

/// The store's commits in their one order ([`super::DocStore::commits`]), how many of them are
/// on disk ([`super::DocStore::durable_through`]), and the group not yet durable.
#[derive(Default)]
pub(crate) struct Commits {
    made: AtomicU64,
    durable: AtomicU64,
    group: Mutex<Group>,
    clock: Mutex<Option<Weak<Clock>>>,
    /// A commit failed at the disk: the store waits to be reopened (module docs).
    failed: AtomicBool,
    /// How many times a commit failed at the disk ([`Commits::epoch`]).
    epoch: AtomicU64,
    /// The commit being made raised a doc's seq floor (`seq_floor.rs`): it waits for the disk.
    floor_raised: AtomicBool,
    /// The store holds lost versions (`seq_floor.rs`): reads of a version check them.
    lost_known: AtomicBool,
    /// Told each time a commit reaches the disk, or the store's epoch ends ([`Commits::wait`]).
    on_disk: Condvar,
    /// Test builds: the calls of [`super::DocStore::on_disk`] on this store that had to make a
    /// commit wait for the disk themselves.
    #[cfg(test)]
    forced: AtomicU64,
    /// Test builds: the commits that waited for the disk (each a sync of the store file).
    #[cfg(test)]
    syncs: AtomicU64,
}

impl std::fmt::Debug for Commits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Commits")
            .field("made", &self.made())
            .field("durable", &self.durable())
            .field("pending", &self.pending())
            .finish()
    }
}

impl Commits {
    pub(super) fn made(&self) -> u64 {
        self.made.load(Ordering::SeqCst)
    }

    pub(super) fn durable(&self) -> u64 {
        self.durable.load(Ordering::SeqCst)
    }

    /// The commits made since the last durable one.
    pub(super) fn pending(&self) -> u32 {
        self.group_lock().pending
    }

    fn group_lock(&self) -> std::sync::MutexGuard<'_, Group> {
        self.group.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn set_clock(&self, clock: Weak<Clock>) {
        *self.clock.lock().unwrap_or_else(|p| p.into_inner()) = Some(clock);
    }

    fn now(&self) -> Option<u64> {
        let c = self
            .clock
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(Weak::upgrade);
        c.map(|c| c())
    }

    /// Whether the group made at `now` is past `max_ms`.
    fn late(g: &Group, now: Option<u64>, max_ms: u64) -> bool {
        // the plant: the time bound never checked
        if crate::beta_plant::planted("group-ms-ignored") {
            return false;
        }
        matches!((g.first_ms, now), (Some(f), Some(n)) if n.saturating_sub(f) >= max_ms)
    }

    /// Whether the commit about to be made waits for the disk (`commit` the store's setting,
    /// `barrier` a commit something outside the store depends on), and the clock's time.
    pub(super) fn next(&self, commit: CommitDurability, barrier: bool) -> (bool, Option<u64>) {
        let CommitDurability::Grouped {
            max_changes,
            max_ms,
        } = commit
        else {
            return (true, None);
        };
        let now = self.now();
        if barrier {
            return (true, now);
        }
        let g = self.group_lock();
        // the plant: the count never checked
        let full = g.pending.saturating_add(1) >= max_changes
            && !crate::beta_plant::planted("group-changes-ignored");
        (full || Self::late(&g, now, max_ms), now)
    }

    /// A commit made (`durable`: it waited for the disk), at `now`. Called in the writer's turn,
    /// as [`Commits::fail`] is, so the epoch is the one the commit was made in.
    pub(super) fn committed(&self, durable: bool, now: Option<u64>) {
        let mut g = self.group_lock();
        let made = self.made.fetch_add(1, Ordering::SeqCst) + 1;
        if durable {
            self.durable.fetch_max(made, Ordering::SeqCst);
            g.empty();
            #[cfg(test)]
            self.syncs.fetch_add(1, Ordering::SeqCst);
            self.on_disk.notify_all();
        } else {
            g.pending += 1;
            if g.first_ms.is_none() {
                g.first_ms = now;
            }
        }
        g.note(CommitMark {
            epoch: self.epoch(),
            commit: made,
        });
    }

    /// The last commit counted, with the epoch it stands in: read together. A commit made is
    /// readable just before it is counted, so for a mark that covers a read, hold the writer's
    /// turn ([`super::DocStore::begin_read_marked`]).
    pub(super) fn mark(&self) -> CommitMark {
        let _g = self.group_lock();
        CommitMark {
            epoch: self.epoch(),
            commit: self.made(),
        }
    }

    /// The commits the calling thread makes are noted from here ([`super::DocStore::marked`]).
    pub(super) fn marking(&self) -> Marking<'_> {
        let mut g = self.group_lock();
        g.marking.push((std::thread::current().id(), None));
        Marking {
            count: self,
            epoch: self.epoch(),
        }
    }

    /// Where the commit at `mark` stands ([`super::DocStore::commit_state`]).
    pub(super) fn state(&self, mark: CommitMark) -> CommitState {
        let g = self.group_lock();
        // the plant: the position alone, whatever was lost since
        if mark.epoch != self.epoch() && !crate::beta_plant::planted("mark-ignores-the-epoch") {
            return g.ended(mark);
        }
        if mark.commit <= self.durable() {
            CommitState::OnDisk
        } else {
            CommitState::Waiting
        }
    }

    /// The commit being made raised a seq floor: it waits for the disk (`seq_floor.rs`).
    pub(super) fn raise_floor(&self) {
        self.floor_raised.store(true, Ordering::SeqCst);
    }

    /// Whether the commit being made raised a seq floor (and the mark cleared).
    pub(super) fn take_floor_raised(&self) -> bool {
        self.floor_raised.swap(false, Ordering::SeqCst)
    }

    pub(super) fn set_lost_known(&self) {
        self.lost_known.store(true, Ordering::SeqCst);
    }

    pub(super) fn lost_known(&self) -> bool {
        self.lost_known.load(Ordering::SeqCst)
    }

    /// A commit failed at the disk (module docs): the rollback epoch moves on too, and
    /// the one that ended keeps how far it got on disk.
    pub(super) fn fail(&self) {
        let mut g = self.group_lock();
        let (epoch, durable) = (self.epoch(), self.durable());
        match g.ended.last_mut() {
            Some((last, d)) if *d == durable => *last = epoch,
            _ => g.ended.push((epoch, durable)),
        }
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.failed.store(true, Ordering::SeqCst);
        self.on_disk.notify_all();
    }

    /// The rollback epoch: how many times a commit failed at the disk since the store
    /// was opened. A live doc loaded at an earlier epoch may hold changes the store's reopen
    /// dropped, so it is refused until it is loaded again, even once the store takes
    /// transactions again (module docs).
    pub(super) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// The store reopened at its durable prefix: everything it holds is durable, no group
    /// waits, and it takes transactions again. Called before any transaction can begin on the
    /// reopened store: one made durable here must not be a commit made since.
    pub(super) fn reopened(&self) {
        let mut g = self.group_lock();
        self.durable.fetch_max(self.made(), Ordering::SeqCst);
        g.empty();
        self.failed.store(false, Ordering::SeqCst);
        self.on_disk.notify_all();
    }

    /// Where the commit at `mark` stands once it is on disk or lost, or `within` has passed
    /// (then [`CommitState::Waiting`]): told by the commit that covers it, no polling.
    pub(super) fn wait(&self, mark: CommitMark, within: Duration) -> CommitState {
        let end = Instant::now() + within;
        let mut g = self.group_lock();
        loop {
            let state = if mark.epoch != self.epoch() {
                g.ended(mark)
            } else if mark.commit <= self.durable() {
                CommitState::OnDisk
            } else {
                CommitState::Waiting
            };
            let left = end.saturating_duration_since(Instant::now());
            if state != CommitState::Waiting || left.is_zero() {
                return state;
            }
            g = match self.on_disk.wait_timeout(g, left) {
                Ok((g, _)) => g,
                Err(p) => p.into_inner().0,
            };
        }
    }

    /// Test builds: the commits that waited for the disk so far.
    #[cfg(test)]
    pub(super) fn syncs(&self) -> u64 {
        self.syncs.load(Ordering::SeqCst)
    }

    /// Test builds: a call of [`super::DocStore::on_disk`] on this store made a commit wait.
    #[cfg(test)]
    pub(super) fn note_forced(&self) {
        self.forced.fetch_add(1, Ordering::SeqCst);
    }

    /// Test builds: the calls of [`super::DocStore::on_disk`] on this store that made a commit wait.
    #[cfg(test)]
    pub(super) fn forced(&self) -> u64 {
        self.forced.load(Ordering::SeqCst)
    }

    /// Whether the group is due at the tick (grouped, not empty, past `max_ms`).
    pub(super) fn due_at_tick(&self, commit: CommitDurability) -> bool {
        let CommitDurability::Grouped { max_ms, .. } = commit else {
            return false;
        };
        let now = self.now();
        let g = self.group_lock();
        g.pending > 0 && Self::late(&g, now, max_ms)
    }
}

/// Where a thread stands in a commit or a reopen: what a row's other thread does right there
/// ([`steps::at`], test builds only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// A write found the store whole, and hasn't asked for its turn yet.
    Checked,
    /// A commit is made and readable, and not counted yet (the writer's turn held).
    Applied,
    /// A commit is made and counted, the writer's turn passed on.
    Counted,
    /// A reopened store takes transactions.
    Reopened,
}

/// The steps a row stops at.
pub(crate) mod steps {
    use super::Step;

    #[cfg(test)]
    type Act = (Step, Box<dyn FnOnce()>);

    #[cfg(test)]
    thread_local! {
        static NEXT: std::cell::RefCell<Option<Act>> = const { std::cell::RefCell::new(None) };
    }

    /// This thread runs `act` the next time it reaches `step`, once.
    #[cfg(test)]
    pub(crate) fn at(step: Step, act: impl FnOnce() + 'static) {
        NEXT.with(|n| *n.borrow_mut() = Some((step, Box::new(act))));
    }

    /// Whether this thread's act ran (or none was set).
    #[cfg(test)]
    pub(crate) fn ran() -> bool {
        NEXT.with(|n| n.borrow().is_none())
    }

    #[cfg(test)]
    pub(crate) fn reached(step: Step) {
        let act = NEXT.with(|n| {
            let mut n = n.borrow_mut();
            let due = n.as_ref().is_some_and(|(at, _)| *at == step);
            due.then(|| n.take()).flatten()
        });
        if let Some((_, act)) = act {
            act();
        }
    }

    /// Outside test builds: nothing stops.
    #[cfg(not(test))]
    #[inline]
    pub(crate) fn reached(_: Step) {}
}
