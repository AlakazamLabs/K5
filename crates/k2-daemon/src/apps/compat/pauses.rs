//! When a background job tries a database again whose last try failed or
//! reached its time limit: after a pause. Each failure in a row doubles the
//! pause, and a pause is never shorter than ten times what the try took.
//! One round tries at most [`AGAIN`] of them.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Databases that failed last time, tried in one round.
const AGAIN: usize = 2;

pub(crate) struct Pauses {
    first: Duration,
    longest: Duration,
    /// database -> (failures in a row, not before)
    of: Mutex<Option<HashMap<String, (u32, Instant)>>>,
}

impl Pauses {
    pub(crate) const fn new(first: Duration, longest: Duration) -> Pauses {
        Pauses { first, longest, of: Mutex::new(None) }
    }

    fn lock(&self) -> MutexGuard<'_, Option<HashMap<String, (u32, Instant)>>> {
        self.of.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Of `dbs`, the ones to try now: every one that worked last time, then
    /// the [`AGAIN`] that have waited longest.
    pub(crate) fn ready(&self, dbs: Vec<String>) -> Vec<String> {
        let g = self.lock();
        let Some(of) = g.as_ref() else { return dbs };
        let now = Instant::now();
        let (failed, mut ready): (Vec<String>, Vec<String>) = dbs.into_iter().partition(|db| of.contains_key(db));
        let mut failed: Vec<(Instant, String)> = failed.into_iter().map(|db| (of[&db].1, db)).filter(|(at, _)| now >= *at).collect();
        failed.sort();
        ready.extend(failed.into_iter().take(AGAIN).map(|(_, db)| db));
        ready
    }

    /// Whether `db` may be tried now.
    pub(crate) fn due(&self, db: &str) -> bool {
        self.lock().as_ref().and_then(|of| of.get(db)).is_none_or(|(_, at)| Instant::now() >= *at)
    }

    /// Forget every database that isn't `there` any more: one made later
    /// with the same name starts without a pause.
    pub(crate) fn keep(&self, there: impl Fn(&str) -> bool) {
        if let Some(of) = self.lock().as_mut() {
            of.retain(|db, _| there(db));
        }
    }

    /// It worked: whether it had failed before.
    pub(crate) fn worked(&self, db: &str) -> bool {
        self.lock().as_mut().is_some_and(|of| of.remove(db).is_some())
    }

    /// It failed after `took`. The pause, when this is the first failure in
    /// a row (the one to log).
    pub(crate) fn failed(&self, db: &str, took: Duration) -> Option<Duration> {
        let mut g = self.lock();
        let e = g.get_or_insert_with(HashMap::new).entry(db.to_string()).or_insert((0, Instant::now()));
        let pause = self.first.saturating_mul(1 << e.0.min(16)).max(took.saturating_mul(10)).min(self.longest);
        *e = (e.0.saturating_add(1), Instant::now() + pause);
        (e.0 == 1).then_some(pause)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn pauses_grow_and_stop_at_the_longest() {
        let p = Pauses::new(5 * S, 60 * S);
        assert_eq!(p.ready(vec!["b".into(), "a".into()]), ["b", "a"]);
        assert_eq!(p.failed("a", S), Some(10 * S), "ten times what it took");
        assert_eq!(p.ready(vec!["a".into(), "b".into()]), ["b"], "a paused one isn't due");
        assert_eq!(p.failed("a", Duration::ZERO), None, "logged once");
        let left = |p: &Pauses| p.lock().as_ref().unwrap()["a"].1.saturating_duration_since(Instant::now());
        assert!(left(&p) > 9 * S && left(&p) <= 10 * S, "the second doubles");
        for _ in 0..40 {
            p.failed("a", Duration::ZERO);
        }
        assert!(left(&p) > 59 * S && left(&p) <= 60 * S, "{:?}", left(&p));
        assert!(p.worked("a"), "it had failed");
        assert!(!p.worked("a"));
        assert_eq!(p.failed("a", Duration::ZERO), Some(5 * S), "and starts over");
    }

    #[test]
    fn databases_that_failed_come_last_two_in_a_round() {
        let p = Pauses::new(Duration::ZERO, 60 * S);
        for db in ["d", "a", "c"] {
            p.failed(db, Duration::ZERO);
        }
        let all = || ["a", "b", "c", "d", "e"].map(String::from).to_vec();
        assert_eq!(p.ready(all()), ["b", "e", "d", "a"], "the longest waiting first");
        p.failed("d", Duration::ZERO);
        p.failed("a", Duration::ZERO);
        assert_eq!(p.ready(all()), ["b", "e", "c", "d"], "each gets its turn");
    }

    #[test]
    fn a_database_that_is_gone_is_forgotten_and_long_tries_stay_in_bounds() {
        let p = Pauses::new(5 * S, 60 * S);
        assert_eq!(p.failed("a", Duration::MAX), Some(60 * S));
        p.failed("b", Duration::ZERO);
        assert!(!p.due("a") && !p.due("b") && p.due("c"));
        p.keep(|db| db == "b");
        assert!(p.due("a") && !p.due("b"));
        assert_eq!(p.failed("a", Duration::ZERO), Some(5 * S), "as if new");
    }
}
