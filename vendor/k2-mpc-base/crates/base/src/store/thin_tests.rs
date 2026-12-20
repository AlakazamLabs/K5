//! Which versions retention removes ([`super::thin`]), by the list alone: played save by save over
//! days of them, and the cases a session takes long to make.

use super::thin::{before_restores, kept_of, thin_plan, Kept, Order, Retention};
use super::thin::{RESTORES_KEPT, THINNED_PER_PASS};
use super::{VersionId, VersionInfo, VersionReason};

const MIN: u64 = 60_000;
const H: u64 = 60 * MIN;
const D: u64 = 24 * H;
const BYTES: u64 = 50_000;

const LIMITS: Retention = Retention {
    keep_all_ms: 30 * D,
    hourly_until_ms: 90 * D,
    max_count: 500,
    max_bytes: 64 << 20,
    order: Order::SmallestHole,
};

fn head(id: VersionId, at_ms: u64, author: &str, reason: VersionReason) -> VersionInfo {
    VersionInfo {
        original: reason == VersionReason::Import,
        kit_name: false,
        id,
        seq: id,
        at_ms,
        reason,
        name: None,
        authors: vec![author.to_owned()],
        bytes: BYTES,
        redacted: vec![],
        unreadable: false,
    }
}

/// What a pass leaves of `heads`, and how many it removes.
fn pass(heads: &mut Vec<VersionInfo>, now: u64, r: &Retention) -> usize {
    let gone: Kept = thin_plan(heads, &kept_of(heads, &Kept::new(), None), now, r)
        .into_iter()
        .collect();
    let had = heads.len();
    heads.retain(|v| !gone.contains(&v.id));
    assert_eq!(had - heads.len(), gone.len(), "control: the plan's ids");
    gone.len()
}

/// A doc's versions as retention sees them, thinned once a minute.
struct Played {
    heads: Vec<VersionInfo>,
    now: u64,
    last_tick: u64,
    last_id: VersionId,
    /// What each version takes.
    bytes: u64,
    removed: usize,
}

impl Played {
    /// The import's version, at day 400.
    fn new() -> Self {
        let now = 400 * D;
        Self {
            heads: vec![head(1, now, "kit:import", VersionReason::Import)],
            now,
            last_tick: 0,
            last_id: 1,
            bytes: BYTES,
            removed: 0,
        }
    }

    /// `author` saves, then `gap` goes by.
    fn save(&mut self, author: &str, gap: u64) {
        self.last_id += 1;
        let mut v = head(self.last_id, self.now, author, VersionReason::External);
        v.bytes = self.bytes;
        self.heads.push(v);
        self.now += gap;
        if self.now - self.last_tick >= MIN {
            self.last_tick = self.now;
            self.removed += pass(&mut self.heads, self.now, &LIMITS);
        }
    }

    /// Five saves a day for 29 days by one author. Returns when the next day starts.
    fn a_month(&mut self) -> u64 {
        for _ in 0..29 {
            (0..4).for_each(|_| self.save("ann", 2 * H));
            self.save("ann", 16 * H);
        }
        assert_eq!(self.heads.len(), 146, "control: all of the month is there");
        self.now
    }

    /// The versions left from before `t`, the original not counted.
    fn before(&self, t: u64) -> usize {
        self.heads.iter().skip(1).filter(|v| v.at_ms < t).count()
    }

    fn full(&self) {
        let n = self.heads.len();
        assert!((490..=520).contains(&n), "control: at the limit: {n}");
    }
}

/// A save every 6 seconds for a whole day, 14,400 of them, leaves at least half of the versions
/// from before it. `MPC_BETA_PLANT=versions-oldest-first` (the order before) fails it.
#[test]
fn a_flood_cannot_empty_the_past() {
    let mut p = Played::new();
    let t = p.a_month();
    (0..14_400).for_each(|_| p.save("bot", 6_000));
    assert!(p.removed > 13_900, "control: {} went", p.removed);
    p.full();
    let left = p.before(t);
    assert!(
        left >= 73,
        "row: {left} of the 145 versions before the flood"
    );
}

/// Who saves decides which of a burst's versions stay, never how many: two authors taking turns
/// at every save, or every tenth, keep as many versions as one alone, and leave as much of the
/// month before. A guard, not a fault's row: it held with the order before too, which never looked
/// at authors. `MPC_BETA_PLANT=handovers-kept-outright` (the last version before another author
/// always stays, whatever its hole) fails it.
#[test]
fn taking_turns_gains_nothing() {
    let played = |turn: usize| {
        let mut p = Played::new();
        let t = p.a_month();
        for k in 0..1_000 {
            let other = turn > 0 && (k / turn) % 2 == 1;
            p.save(if other { "cat" } else { "bot" }, 36_000);
        }
        (p.heads.len(), p.before(t))
    };
    let alone = played(0);
    assert!((490..=520).contains(&alone.0), "control: at the limit");
    for turn in [1, 10] {
        let turns = played(turn);
        assert_eq!(turns.0, alone.0, "row: turns of {turn}: how many are left");
        assert!(
            turns.1.abs_diff(alone.1) <= 5,
            "row: turns of {turn}: {} of the month before, {} for one author",
            turns.1,
            alone.1
        );
    }
}

/// With a turn every ten saves, the last version of each turn is kept ahead of the others of its
/// burst, as many as fit: at 50 KB a version, with room for 500, nearly all 99; at 1 MB, with room
/// for 67, about one in four, where the order before left the last six.
/// `MPC_BETA_PLANT=authors-not-seen` fails it.
#[test]
fn the_last_version_before_another_author_stays() {
    for (bytes, at_least) in [(BYTES, 95), (1_000_000, 20)] {
        let mut p = Played::new();
        p.bytes = bytes;
        (0..29 * 5).for_each(|_| p.save("ann", D / 5));
        let mut last = Vec::new();
        for k in 0..1_000 {
            p.save(["bot", "cat"][(k / 10) % 2], 36_000);
            if k % 10 == 9 && k < 990 {
                last.push(p.last_id);
            }
        }
        assert_eq!(last.len(), 99, "control: the handovers");
        let there = |id: &&VersionId| p.heads.iter().any(|v| v.id == **id);
        let left = last.iter().filter(there).count();
        let n = p.heads.len();
        eprintln!("handovers at {bytes} bytes: {left} of 99 left, {n} versions");
        assert!(
            left >= at_least,
            "row: {bytes} bytes: {left} of 99 handovers are left, of {n} versions"
        );
    }
}

/// A day of saves under a clock a year ahead takes the place of no version made since, nor of the
/// month before. `MPC_BETA_PLANT=future-not-now` fails it.
#[test]
fn a_clock_that_ran_ahead_takes_no_place() {
    let mut p = Played::new();
    let t = p.a_month();
    for k in 0..400 {
        p.last_id += 1;
        let at = p.now + 365 * D + k * MIN;
        let v = head(p.last_id, at, "bot", VersionReason::External);
        p.heads.push(v);
    }
    let ahead = p.heads.iter().filter(|v| v.at_ms > p.now).count();
    assert_eq!(ahead, 400, "control: the versions from the future");
    (0..400).for_each(|_| p.save("bot", 5 * MIN));
    p.full();
    let since = p.heads.iter().filter(|v| v.at_ms >= t && v.at_ms < p.now);
    let (since, before) = (since.count(), p.before(t));
    assert!(
        since >= 250 && before >= 73,
        "row: {since} of the 400 made since, {before} of the 145 before"
    );
}

/// Where the original is gone (an older kit took it), the oldest version left goes last: saves
/// don't wear the past off from its end. `MPC_BETA_PLANT=oldest-not-last` fails it.
#[test]
fn without_its_original_a_doc_keeps_its_oldest() {
    let mut p = Played::new();
    p.a_month();
    p.heads.remove(0);
    let oldest = p.heads[0].id;
    assert_eq!(
        p.heads[0].reason,
        VersionReason::External,
        "control: no original"
    );
    (0..1_000).for_each(|_| p.save("bot", 36_000));
    p.full();
    assert_eq!(p.heads[0].id, oldest, "row: the oldest left");
}

/// What is never thinned counts towards neither limit, and stays when it alone is over one: the
/// original, a named version, the newest. `MPC_BETA_PLANT=newest-not-kept` fails it.
#[test]
fn what_is_never_thinned_takes_no_place() {
    let mut heads: Vec<_> = (1..=12)
        .map(|i| head(i, 1_000 + i * MIN, "ann", VersionReason::Idle))
        .collect();
    heads[0].reason = VersionReason::Import;
    heads[0].original = true;
    heads[5].name = Some("mine".into());
    for i in [0, 5, 11] {
        heads[i].bytes = 1 << 30;
    }
    for order in [Order::SmallestHole, Order::OldestFirst] {
        let r = Retention {
            max_count: 4,
            order,
            ..LIMITS
        };
        let mut left = heads.clone();
        let gone = pass(&mut left, D, &r);
        assert_eq!(gone, 5, "row: {order:?}: four others have room");
        for i in [0, 5, 11] {
            let there = left.contains(&heads[i]);
            assert!(there, "row: {order:?}: version {} stays", heads[i].id);
        }
        assert_eq!(pass(&mut left, D, &r), 0, "row: {order:?}: it settles");
    }
}

/// A structured doc's go oldest first, the named ones and the newest apart.
/// `MPC_BETA_PLANT=names-counted` fails it.
#[test]
fn a_structured_docs_oldest_goes_first() {
    let mut heads: Vec<_> = (1..=10)
        .map(|i| head(i, 1_000 + i, "ann", VersionReason::Idle))
        .collect();
    heads[0].name = Some("v1".into());
    let r = Retention {
        max_count: 4,
        order: Order::OldestFirst,
        ..LIMITS
    };
    let gone = thin_plan(&heads, &kept_of(&heads, &Kept::new(), None), 2_000, &r);
    assert_eq!(gone, vec![2, 3, 4, 5], "row: named 1 and newest 10 apart");
}

/// Past 30 days the newest of each hour stays, past 90 of each day, beside the named ones.
#[test]
fn past_a_month_one_an_hour_then_one_a_day() {
    let now = 200 * D;
    let mut heads = Vec::new();
    let mut at = 0;
    while at < now {
        let mut v = head(heads.len() as u64 + 1, at, "ann", VersionReason::Idle);
        v.name = (at % (50 * D) == 0).then(|| "kept".to_owned());
        heads.push(v);
        at += 10 * MIN;
    }
    let all = heads.clone();
    let r = Retention {
        max_count: usize::MAX,
        max_bytes: u64::MAX,
        ..LIMITS
    };
    let mut passes = 0;
    while pass(&mut heads, now, &r) > 0 {
        passes += 1;
        assert!(passes < 100, "control: it ends");
    }
    let count = |of: &[VersionInfo], ages: std::ops::RangeInclusive<u64>, named: bool| {
        let one = |v: &&VersionInfo| ages.contains(&(now - v.at_ms)) && v.name.is_some() == named;
        of.iter().filter(one).count() as u64
    };
    let ever = 0..=u64::MAX;
    assert_eq!(
        count(&heads, ever.clone(), true),
        count(&all, ever, true),
        "row: the named ones"
    );
    let month = 0..=30 * D;
    assert_eq!(
        count(&heads, month.clone(), false),
        count(&all, month, false),
        "row: all of the last 30 days"
    );
    let mid = count(&heads, 30 * D + 1..=90 * D, false);
    assert!((60 * 24 - 1..=60 * 24 + 1).contains(&mid), "row: {mid}");
    let old = count(&heads, 90 * D + 1..=u64::MAX, false);
    assert!((109..=111).contains(&old), "row: {old}");
}

/// A doc far over its limit loses at most [`THINNED_PER_PASS`] versions a pass, in either order and
/// in the bands, and gets to its limit. `MPC_BETA_PLANT=pass-unbounded` fails it.
#[test]
fn a_pass_removes_a_bounded_number() {
    for order in [Order::SmallestHole, Order::OldestFirst] {
        // a minute apart; then the same past 30 days, where the bands take them
        for now in [2 * D, 60 * D] {
            let mut heads: Vec<_> = (1..=2_000)
                .map(|i| head(i, i * MIN, "ann", VersionReason::Idle))
                .collect();
            let r = Retention { order, ..LIMITS };
            let mut went = Vec::new();
            loop {
                let n = pass(&mut heads, now, &r);
                if n == 0 {
                    break;
                }
                went.push(n);
                assert!(went.len() < 100, "control: it ends");
            }
            assert!(
                went.iter().all(|n| *n <= THINNED_PER_PASS),
                "row: {order:?}: the passes removed {went:?}"
            );
            assert!(went.len() >= 3, "control: more than one pass: {went:?}");
            assert!(
                heads.len() <= LIMITS.max_count + 1,
                "row: {order:?}: it ends at the limit: {}",
                heads.len()
            );
        }
    }
}

/// When a big version has to go, the small ones that went before it for next to nothing go back:
/// 300 tiny ones of today, whose bytes all together are less than what has to go, are still there.
/// `MPC_BETA_PLANT=small-not-put-back` fails it.
#[test]
fn small_versions_that_still_fit_go_back() {
    const BIG: u64 = 1 << 20;
    const TINY: u64 = 600;
    let now = 100 * D;
    let mut heads = vec![head(1, now - 25 * D, "ann", VersionReason::Import)];
    // 62 big ones, nine hours apart, up to yesterday
    for i in 0..62 {
        let at = now - 24 * D + i * 9 * H;
        let mut v = head(heads.len() as u64 + 1, at, "ann", VersionReason::Idle);
        v.bytes = BIG;
        heads.push(v);
    }
    // 300 tiny ones in the last five hours, then one of half the size and three big ones
    for i in 0..304 {
        let at = now - 304 * MIN + i * MIN;
        let mut v = head(heads.len() as u64 + 1, at, "ann", VersionReason::Idle);
        v.bytes = match i {
            0..=299 => TINY,
            300 => BIG / 2,
            _ => BIG,
        };
        heads.push(v);
    }
    let small = |h: &[VersionInfo]| h.iter().filter(|v| v.bytes == TINY).count();
    assert_eq!(small(&heads), 300, "control: the small ones");
    let gone = pass(&mut heads, now, &LIMITS);
    assert!(gone > 0, "control: over the limit");
    let left: u64 = heads.iter().skip(1).rev().skip(1).map(|v| v.bytes).sum();
    assert!(left <= LIMITS.max_bytes, "row: within the limit: {left}");
    let there = small(&heads);
    assert!(there >= 295, "row: {there} of the 300 tiny ones");
}

/// The state before each of the last ten restores is found by the change that follows it: the
/// newest version there, whatever cut it, and one look a version at most.
#[test]
fn the_state_before_a_restore_is_found_by_the_change_after_it() {
    // two versions at each even change; every fourth change after one is a restore
    let mut heads = Vec::new();
    for i in 0..60 {
        for _ in 0..2 {
            let id = heads.len() as u64 + 1;
            let mut v = head(id, id * MIN, "ann", VersionReason::Idle);
            v.seq = i * 2;
            heads.push(v);
        }
    }
    let mut looks = 0;
    let kept = before_restores(&heads, |seq| {
        looks += 1;
        Ok((seq < 118).then_some((seq + 1, seq % 4 == 0)))
    })
    .unwrap();
    assert_eq!(kept.len(), RESTORES_KEPT, "row: the last ten");
    assert!(looks <= 42, "row: {looks} looks");
    for v in &heads {
        let newest = v.id % 2 == 0;
        let want = newest && v.seq % 4 == 0 && (80..118).contains(&v.seq);
        assert_eq!(kept.contains(&v.id), want, "row: version at {}", v.seq);
    }
}

/// The original is kept whatever its age, and neither limit counts it: with it or without it the
/// same others go, also when it alone is over the byte limit.
/// `MPC_BETA_PLANT=original-not-kept` fails it.
#[test]
fn thinning_leaves_the_original_out() {
    let mut heads: Vec<_> = (1..=10)
        .map(|i| head(i, 1_000 + i, "ann", VersionReason::Idle))
        .collect();
    heads[0].original = true;
    let plan = |heads: &[VersionInfo], at: u64, max_count, max_bytes, order| {
        let r = Retention {
            max_count,
            max_bytes,
            order,
            ..LIMITS
        };
        thin_plan(heads, &kept_of(heads, &Kept::new(), None), at, &r)
    };
    let oldest = Order::OldestFirst;
    for (bytes, at) in [(10, 2_000), (1 << 30, 2_000), (1 << 30, 400 * D)] {
        heads[0].bytes = bytes;
        for (count, most) in [(4, 1 << 20), (500, 4 * BYTES), (500, 1 << 20)] {
            let others = plan(&heads[1..], at, count, most, oldest);
            assert_eq!(
                plan(&heads, at, count, most, oldest),
                others,
                "row: {bytes} bytes, at most {count} or {most} bytes"
            );
            let by_hole = plan(&heads, at, count, most, Order::SmallestHole);
            assert!(
                !by_hole.contains(&1) && by_hole.len() == others.len(),
                "row: {bytes} bytes, by the holes, as many go: {by_hole:?}"
            );
        }
    }
    let gone = plan(&heads, 2_000, 4, 1 << 20, oldest);
    assert_eq!(gone, vec![2, 3, 4, 5], "control: the others go");
}
