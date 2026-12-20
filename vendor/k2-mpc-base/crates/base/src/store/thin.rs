//! Version retention: which of a doc's versions go when there are too many
//! (`docs/SESSIONS.md`, "Versions and history").
//!
//! What is never thinned ([`Kept`]) counts towards neither limit, so it never takes the place of
//! the others. Every kind of it has its own end: the newest version, the states around the last
//! outside save and the version an app has open are at most one each per doc, the original too,
//! the states before a restore are the last [`RESTORES_KEPT`], and a version a waiting note names
//! (the session that holds the notes passes them in, `waiting`) stays only while its note waits.
//! Names are the exception: they stay until somebody takes them off.
//!
//! Of the others, first the hourly and daily bands, then, over a limit, in [`Order`]. A pass
//! removes at most [`THINNED_PER_PASS`]; the next one goes on.

use std::collections::{BTreeSet, HashMap, HashSet};

use redb::ReadableTable;

use super::WriteAs;
use super::{history::CHANGES, VersionInfo};
use super::{names, DocId, DocStore, StoreError, VersionId, VersionReason};
use crate::beta_plant::planted;
use crate::store::ChangeKind;

/// The versions a pass removes at most, in one transaction.
pub(crate) const THINNED_PER_PASS: usize = 500;

/// How many restores have the state before them kept.
pub(crate) const RESTORES_KEPT: usize = 10;

/// Version retention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Retention {
    pub keep_all_ms: u64,
    pub hourly_until_ms: u64,
    pub max_count: usize,
    pub max_bytes: u64,
    pub order: Order,
}

/// Which version goes first when a doc is over a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    /// The oldest: a structured doc's. Its notes and labels name "the version before", which must
    /// not be one from before a gap.
    OldestFirst,
    /// The one that leaves the smallest hole for its age: the time between its two neighbours over
    /// how long ago it was. Ten minutes are a big hole in today's work and nothing in last month's.
    SmallestHole,
}

/// Test builds only: what this thread's retention did, a word for each read of the store and each
/// list it built ([`WORK`]).
#[cfg(test)]
pub(crate) fn did(what: &'static str) {
    WORK.with(|w| w.borrow_mut().push(what));
}

/// Outside test builds: nothing is noted.
#[cfg(not(test))]
#[inline]
pub(crate) fn did(_: &'static str) {}

#[cfg(test)]
thread_local! {
    pub(crate) static WORK: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The docs whose last pass found nothing to go, and until when nothing can: a version's head and
/// its content are one value in the store, which reads it whole, so a pass reads every version of
/// the doc. In memory only, so the first pass after a load reads. What can give a pass something to
/// do forgets it ([`DocStore::versions_moved`]): a version added, a name given or taken off, the
/// version an app has open moved, a restore (the eleventh last loses its state before); the limits
/// change with the session's load, which forgets it too.
#[derive(Default)]
pub(super) struct Quiet(std::sync::Mutex<HashMap<DocId, std::ops::Range<u64>>>);

impl Quiet {
    fn docs(&self) -> std::sync::MutexGuard<'_, HashMap<DocId, std::ops::Range<u64>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Nothing of `id` can go from `now` until `until`.
    fn note(&self, id: DocId, now: u64, until: u64) {
        self.docs().insert(id, now..until);
    }

    /// A clock set back before the pass that noted it is no time it knows of.
    fn holds(&self, id: DocId, now: u64) -> bool {
        self.docs().get(&id).is_some_and(|q| q.contains(&now))
    }
}

/// When a version that competes next comes into another band, where it may go with no other change:
/// past `keep_all_ms` to one an hour, past `hourly_until_ms` to one a day.
fn next_band(heads: &[VersionInfo], kept: &Kept, now: u64, r: &Retention) -> u64 {
    let free = heads.iter().filter(|v| !kept.contains(&v.id));
    free.flat_map(|v| [r.keep_all_ms, r.hourly_until_ms].map(|d| v.at_ms.saturating_add(d)))
        .map(|last| last.saturating_add(1))
        .filter(|at| *at > now)
        .min()
        .unwrap_or(u64::MAX)
}

/// The versions retention neither removes nor counts.
pub(crate) type Kept = HashSet<VersionId>;

/// What is never thinned, by the list alone: the named versions but those in `lapsed` (programs' names
/// past their number, [`names::lapsed`]), the original, the newest, the
/// last outside save's and the one before it (the doc as that save found it), and the one at
/// `opened`, the change an app has the file open at.
pub(crate) fn kept_of(heads: &[VersionInfo], lapsed: &Kept, opened: Option<u64>) -> Kept {
    let mut kept = Kept::new();
    // the kit's own name is for older kits: here the original stays as the original
    let named = |v: &&VersionInfo| v.name.is_some() && !v.kit_name && !lapsed.contains(&v.id);
    kept.extend(heads.iter().filter(named).map(|v| v.id));
    let original = heads
        .iter()
        .find(|v| v.original && !planted("original-not-kept"));
    kept.extend(original.map(|v| v.id));
    if !planted("newest-not-kept") {
        kept.extend(heads.last().map(|v| v.id));
    }
    let outside = heads
        .iter()
        .rposition(|v| v.reason == VersionReason::External);
    if let Some(i) = outside.filter(|_| !planted("outside-save-not-kept")) {
        kept.extend(heads[i.saturating_sub(1)..=i].iter().map(|v| v.id));
    }
    if !planted("opened-not-kept") {
        let at = heads.iter().rev().find(|v| Some(v.seq) == opened);
        kept.extend(at.map(|v| v.id));
    }
    kept
}

/// The versions holding the doc as it was before each of its last [`RESTORES_KEPT`] restores. A
/// restore cuts one only when the doc moved since the last version, so they are found by the change
/// that follows them, whatever made them: `next(seq)` is the first change after `seq`, and whether
/// it is a restore. Asked once a version at most, newest first, until that many are found.
pub(crate) fn before_restores(
    heads: &[VersionInfo],
    mut next: impl FnMut(u64) -> Result<Option<(u64, bool)>, StoreError>,
) -> Result<Kept, StoreError> {
    let mut kept = Kept::new();
    if planted("restores-not-kept") {
        return Ok(kept);
    }
    let mut seen = None;
    for v in heads.iter().rev() {
        if kept.len() == RESTORES_KEPT {
            break;
        }
        let Some((change, restore)) = next(v.seq)? else {
            continue;
        };
        // a newer version is at the same state already
        if restore && seen != Some(change) {
            kept.insert(v.id);
        }
        seen = Some(change);
    }
    Ok(kept)
}

/// The versions a pass removes, by id: all but the newest of an hour past `keep_all_ms` and of a
/// day past `hourly_until_ms`, then, while the versions left are over `max_count` or `max_bytes`,
/// in `r.order`. None of `kept`, and those aren't counted. At most [`THINNED_PER_PASS`].
pub(crate) fn thin_plan(
    heads: &[VersionInfo],
    kept: &Kept,
    now: u64,
    r: &Retention,
) -> Vec<VersionId> {
    // the plant: names take the others' room, as they did
    let r = &match planted("names-counted") {
        true => {
            let named = Taken::of(heads.iter().filter(|v| v.name.is_some()));
            Retention {
                max_count: r.max_count.saturating_sub(named.count),
                max_bytes: r.max_bytes.saturating_sub(named.bytes),
                ..*r
            }
        }
        false => *r,
    };
    let mut out = outside_bands(heads, kept, now, r);
    if !planted("pass-unbounded") {
        out.truncate(THINNED_PER_PASS);
    }
    let room = match planted("pass-unbounded") {
        true => usize::MAX,
        false => THINNED_PER_PASS - out.len(),
    };
    if room > 0 {
        let gone: Kept = out.iter().copied().collect();
        let left: Vec<&VersionInfo> = heads.iter().filter(|v| !gone.contains(&v.id)).collect();
        let free = left.iter().copied().filter(|v| !kept.contains(&v.id));
        if Taken::of(free).fits(r) {
            return out;
        }
        let order = match planted("versions-oldest-first") {
            true => Order::OldestFirst,
            false => r.order,
        };
        out.extend(match order {
            Order::OldestFirst => oldest_first(left, kept, r, room),
            Order::SmallestHole => Holes::new(left, kept, now).thin(r, room),
        });
    }
    out.sort_unstable();
    out
}

/// Past `keep_all_ms`, the newest of each hour stays; past `hourly_until_ms`, of each day. The
/// others, oldest first.
fn outside_bands(heads: &[VersionInfo], kept: &Kept, now: u64, r: &Retention) -> Vec<VersionId> {
    const HOUR: u64 = 60 * 60_000;
    const DAY: u64 = 24 * HOUR;
    let mut seen: HashSet<(u8, u64)> = HashSet::new();
    let mut out = Vec::new();
    // newest first, so the newest in each band is the one kept
    for v in heads.iter().rev().filter(|v| !kept.contains(&v.id)) {
        let age = now.saturating_sub(v.at_ms);
        let band = if age <= r.keep_all_ms {
            continue;
        } else if age <= r.hourly_until_ms {
            (0, v.at_ms / HOUR)
        } else {
            (1, v.at_ms / DAY)
        };
        if !seen.insert(band) {
            out.push(v.id);
        }
    }
    out.reverse();
    out
}

/// What the versions that compete take, against the limits.
#[derive(Clone, Copy)]
struct Taken {
    count: usize,
    bytes: u64,
}

impl Taken {
    fn of<'a>(versions: impl Iterator<Item = &'a VersionInfo>) -> Self {
        let none = Taken { count: 0, bytes: 0 };
        versions.fold(none, |t, v| t.with(v))
    }

    fn with(self, v: &VersionInfo) -> Self {
        Taken {
            count: self.count + 1,
            bytes: self.bytes.saturating_add(v.bytes),
        }
    }

    fn without(self, v: &VersionInfo) -> Self {
        Taken {
            count: self.count - 1,
            bytes: self.bytes.saturating_sub(v.bytes),
        }
    }

    fn fits(self, r: &Retention) -> bool {
        self.count <= r.max_count && self.bytes <= r.max_bytes
    }
}

fn oldest_first(
    left: Vec<&VersionInfo>,
    kept: &Kept,
    r: &Retention,
    room: usize,
) -> Vec<VersionId> {
    let free = || left.iter().copied().filter(|v| !kept.contains(&v.id));
    let mut taken = Taken::of(free());
    let mut out = Vec::new();
    for v in free().take(room) {
        if taken.fits(r) {
            break;
        }
        taken = taken.without(v);
        out.push(v.id);
    }
    out
}

/// The versions still there, each with its neighbours, and those that may go by the hole they
/// would leave for their age.
struct Holes<'a> {
    v: Vec<&'a VersionInfo>,
    /// When each was made, no later than now: a version of a clock that ran ahead is no newer than
    /// one made today, and a day of them leaves no hole.
    at: Vec<u64>,
    prev: Vec<Option<usize>>,
    next: Vec<Option<usize>>,
    /// The hole of each that may go; none for one that is kept or gone.
    hole: Vec<Option<u128>>,
    by_hole: BTreeSet<(u128, usize)>,
    now: u64,
}

impl<'a> Holes<'a> {
    fn new(v: Vec<&'a VersionInfo>, kept: &Kept, now: u64) -> Self {
        did("holes");
        let n = v.len();
        let on_time = |v: &&VersionInfo| match planted("future-not-now") {
            true => v.at_ms,
            false => v.at_ms.min(now),
        };
        let mut h = Holes {
            at: v.iter().map(on_time).collect(),
            prev: (0..n).map(|i| i.checked_sub(1)).collect(),
            next: (0..n).map(|i| Some(i + 1).filter(|i| *i < n)).collect(),
            hole: vec![None; n],
            by_hole: BTreeSet::new(),
            now,
            v,
        };
        for i in 0..n {
            if !kept.contains(&h.v[i].id) {
                let hole = h.measure(i);
                h.hole[i] = Some(hole);
                h.by_hole.insert((hole, i));
            }
        }
        h
    }

    /// The time between `i`'s neighbours over its age, in 2^-32. The oldest of all (the original is
    /// gone) and the newest have one neighbour: they go last, or the past would wear off from its
    /// end, one version a save.
    fn measure(&self, i: usize) -> u128 {
        let (Some(p), Some(n)) = (self.prev[i], self.next[i]) else {
            return match planted("oldest-not-last") {
                true => 0,
                false => u128::MAX,
            };
        };
        let age = self.now.saturating_sub(self.at[i]).max(1);
        (u128::from(self.at[n].abs_diff(self.at[p])) << 32) / u128::from(age)
    }

    /// Whether `i` is the last version before the author changes.
    fn hands_over(&self, i: usize) -> bool {
        !planted("authors-not-seen")
            && self.next[i].is_some_and(|n| self.v[n].authors != self.v[i].authors)
    }

    /// The version to go: the one with the smallest hole. Where that is the last before another
    /// author's, a neighbour that isn't such a one goes instead, if its hole is at most twice as
    /// big. So who saves decides which of a burst stay, never how many.
    fn pick(&self) -> Option<usize> {
        let &(hole, i) = self.by_hole.first()?;
        if planted("handovers-kept-outright") {
            let plain = self.by_hole.iter().find(|x| !self.hands_over(x.1));
            return plain.map(|x| x.1);
        }
        if hole == u128::MAX || !self.hands_over(i) {
            return Some(i);
        }
        let instead = [self.prev[i], self.next[i]]
            .into_iter()
            .flatten()
            .filter_map(|n| Some((self.hole[n]?, n)))
            .filter(|&(h, n)| h <= hole.saturating_mul(2) && !self.hands_over(n))
            .min();
        Some(instead.map_or(i, |x| x.1))
    }

    /// Take `i` out: its neighbours are each other's now, and leave bigger holes.
    fn remove(&mut self, i: usize) {
        if let Some(hole) = self.hole[i].take() {
            self.by_hole.remove(&(hole, i));
        }
        let (p, n) = (self.prev[i], self.next[i]);
        if let Some(p) = p {
            self.next[p] = n;
        }
        if let Some(n) = n {
            self.prev[n] = p;
        }
        for x in [p, n].into_iter().flatten() {
            if let Some(was) = self.hole[x] {
                let hole = self.measure(x);
                self.by_hole.remove(&(was, x));
                self.by_hole.insert((hole, x));
                self.hole[x] = Some(hole);
            }
        }
    }

    /// Remove until what competes fits, `room` at most. Then those that fit after all go back, last
    /// removed first: a big version that goes makes room for small ones that went before it for
    /// next to nothing. One look at each removed, so at most `room`.
    fn thin(mut self, r: &Retention, room: usize) -> Vec<VersionId> {
        let free = (0..self.v.len()).filter(|i| self.hole[*i].is_some());
        let mut taken = Taken::of(free.map(|i| self.v[i]));
        let mut gone = Vec::new();
        while !taken.fits(r) && gone.len() < room {
            let Some(i) = self.pick() else {
                break;
            };
            taken = taken.without(self.v[i]);
            gone.push(i);
            self.remove(i);
        }
        if taken.fits(r) && !planted("small-not-put-back") {
            let mut back = HashSet::new();
            for &i in gone.iter().rev() {
                let with = taken.with(self.v[i]);
                if with.fits(r) {
                    taken = with;
                    back.insert(i);
                }
            }
            gone.retain(|i| !back.contains(i));
        }
        gone.into_iter().map(|i| self.v[i].id).collect()
    }
}

/// Version `vid`'s name as the store has it now, or that it has none; `None`: it is gone.
fn name_of(
    t: &impl ReadableTable<(u64, u64), &'static [u8]>,
    id: DocId,
    vid: VersionId,
) -> Result<Option<Option<String>>, StoreError> {
    let Some(b) = t.get((id, vid))? else {
        return Ok(None);
    };
    // (one whose head doesn't decode has no name anybody can tell)
    let head = super::history::dec_version_head(vid, b.value());
    Ok(Some(head.ok().and_then(|h| h.name)))
}

/// What a pass found ([`DocStore::planned`]).
struct Pass {
    heads: Vec<VersionInfo>,
    /// The versions whose name protects them no more.
    lapsed: Kept,
    kept: Kept,
    /// The versions to go.
    gone: Kept,
}

impl DocStore {
    /// Something of doc `id` changed that retention goes by ([`Quiet`]): its next pass reads.
    pub(crate) fn versions_moved(&self, id: DocId) {
        if !planted("quiet-not-forgotten") {
            self.quiet.docs().remove(&id);
        }
    }

    /// The versions of doc `id` a pass removes now.
    fn planned(
        &self,
        id: DocId,
        now: u64,
        r: &Retention,
        waiting: &Kept,
    ) -> Result<Pass, StoreError> {
        let mut heads = self.version_infos(id)?;
        // who wrote a version is kept beside it, and takes its part of the bytes
        let beside = self.version_author_bytes(id)?;
        for h in &mut heads {
            h.bytes += beside.get(&h.id).copied().unwrap_or(0);
        }
        // names past their number only where there are as many: who gave them is looked up then
        let mut lapsed = Kept::new();
        if heads.iter().filter(|v| v.name.is_some()).count() > names::PROGRAM_NAMES_KEPT {
            did("names");
            lapsed = names::lapsed(&heads, &self.program_names(id, false)?);
        }
        // with nothing to go, the heads are read once and no more. What an app has open and the
        // restores only take away from a plan, so they are looked up when there is one
        let mut kept = kept_of(&heads, &lapsed, None);
        kept.extend(waiting);
        let mut gone = thin_plan(&heads, &kept, now, r);
        if !gone.is_empty() || planted("tick-looks-anyway") {
            did("opened");
            let opened = self.opened_rec(id, false)?.map(|o| o.version);
            kept.extend(kept_of(&heads, &lapsed, opened));
            let tx = self.begin_read()?;
            let t = tx.open_table(CHANGES)?;
            kept.extend(before_restores(&heads, |seq| {
                did("change after");
                let after = (id, seq.saturating_add(1))..=(id, u64::MAX);
                let Some(kv) = t.range(after)?.next() else {
                    return Ok(None);
                };
                let (k, v) = kv?;
                let kind = super::history::change_kind(v.value())?;
                Ok(Some((k.value().1, kind == ChangeKind::Restore)))
            })?);
            gone = thin_plan(&heads, &kept, now, r);
        }
        Ok(Pass {
            heads,
            lapsed,
            kept,
            gone: gone.into_iter().collect(),
        })
    }

    /// Every lib test is a check that whatever can give a pass something to do forgets a quiet doc:
    /// where one is passed over, nothing would have gone.
    #[cfg(test)]
    fn check_quiet(
        &self,
        id: DocId,
        now: u64,
        r: &Retention,
        waiting: &Kept,
    ) -> Result<(), StoreError> {
        if !planted("quiet-not-forgotten") {
            let work = WORK.take();
            let gone = self.planned(id, now, r, waiting)?.gone;
            WORK.set(work);
            assert!(gone.is_empty(), "a quiet doc has versions to go: {gone:?}");
        }
        Ok(())
    }

    /// Apply version retention to a doc in one transaction; returns the ids removed. Reads nothing
    /// where the last pass found nothing to go and nothing it goes by has changed since.
    /// The original gets its name ([`super::ORIGINAL_NAME`]) if it has none, for the kits before
    /// [`VersionInfo::original`]: they keep it as they keep any named version.
    /// `waiting`: the versions the session's waiting notes name, kept and not counted, as the rest
    /// of [`Kept`]; the caller forgets a quiet doc ([`DocStore::versions_moved`]) when it changes.
    pub(crate) fn thin_versions(
        &self,
        id: DocId,
        now: u64,
        r: &Retention,
        waiting: &Kept,
        wa: WriteAs,
    ) -> Result<Vec<VersionId>, StoreError> {
        if self.quiet.holds(id, now) && !planted("quiet-not-remembered") {
            #[cfg(test)]
            self.check_quiet(id, now, r, waiting)?;
            return Ok(Vec::new());
        }
        let pass = self.planned(id, now, r, waiting)?;
        let unnamed = |v: &&VersionInfo| v.original && v.name.is_none() && !v.unreadable;
        let unnamed = pass.heads.iter().find(unnamed);
        let unnamed = unnamed.filter(|_| !planted("original-unnamed"));
        if pass.gone.is_empty() {
            let until = next_band(&pass.heads, &pass.kept, now, r);
            self.quiet.note(id, now, until);
            if unnamed.is_none() {
                return Ok(Vec::new());
            }
        }
        let lapsed = &pass.lapsed;
        let w = self.begin_write(wa)?;
        let mut gone = Vec::with_capacity(pass.gone.len());
        {
            let mut t = w.open_table(super::VERSIONS)?;
            // each re-checked inside the transaction: one that got a name since keeps it
            if let Some(v) = unnamed {
                let whole = t
                    .get((id, v.id))?
                    .map(|b| super::dec_version(b.value()).is_ok());
                if whole == Some(false) {
                    // it can't be read: it goes without its name
                    drop(self.version_unread(id, v.id));
                } else if name_of(&t, id, v.id)? == Some(None) {
                    names::set_name_in(&mut t, id, v.id, Some(super::ORIGINAL_NAME))?;
                }
            }
            for v in pass.heads.iter().filter(|v| pass.gone.contains(&v.id)) {
                if name_of(&t, id, v.id)?.is_some_and(|name| name == v.name) {
                    super::history::versions_written(id, false);
                    t.remove((id, v.id))?;
                    super::version_index::remove_in(&w, id, v.id);
                    gone.push(v.id);
                }
            }
        }
        if gone.iter().any(|v| lapsed.contains(v)) {
            names::update_in(&w, names::LIVE, id, |ids| ids.retain(|v| !gone.contains(v)))?;
        }
        // their carriers give their counts back
        super::live_carrier::drop_versions_in(&w, id, &gone, Some(now))?;
        super::version_authors::drop_in(&w, id, &gone)?;
        w.commit()?;
        self.forget_unread(id, &gone);
        Ok(gone)
    }
}
