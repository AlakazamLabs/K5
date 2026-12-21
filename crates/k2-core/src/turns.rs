//! Turns for work that takes a lot of memory: what runs at once stays within
//! a cap, and the rest wait in the order they came, only so many and only so
//! long. A caller that gets no turn says "busy"; it never blocks for good.
//!
//! Blocking: take one on a blocking thread, and never while holding a lock
//! (the database's above all) or another turn.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

pub struct Turns {
    cap: u64,
    line_max: usize,
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    used: u64,
    peak: u64,
    next: u64,
    line: VecDeque<u64>,
}

impl Turns {
    /// At most `cap` units at once, and `line_max` callers waiting.
    pub const fn new(cap: u64, line_max: usize) -> Self {
        let state = State { used: 0, peak: 0, next: 0, line: VecDeque::new() };
        Turns { cap, line_max, state: parking_lot::const_mutex(state), changed: Condvar::new() }
    }

    /// A turn of `units` (more than the cap counts as the whole cap: it runs
    /// alone). `None`: the line is full, or `wait` passed.
    pub fn take(&self, units: u64, wait: Duration) -> Option<Turn<'_>> {
        let units = units.min(self.cap);
        let mut s = self.state.lock();
        if !s.line.is_empty() || s.used + units > self.cap {
            if s.line.len() >= self.line_max {
                return None;
            }
            let me = s.next;
            s.next += 1;
            s.line.push_back(me);
            let until = Instant::now() + wait;
            loop {
                let mine = s.line.front() == Some(&me) && s.used + units <= self.cap;
                let late = !mine && Instant::now() >= until;
                if mine || late {
                    s.line.retain(|t| *t != me);
                }
                if mine {
                    break;
                }
                if late {
                    self.changed.notify_all();
                    return None;
                }
                self.changed.wait_until(&mut s, until);
            }
        }
        s.used += units;
        s.peak = s.peak.max(s.used);
        // The next in line may fit beside this one.
        self.changed.notify_all();
        Some(Turn { turns: self, units })
    }

    /// How many wait now.
    pub fn waiting(&self) -> usize {
        self.state.lock().line.len()
    }

    /// The most units ever out at once.
    pub fn peak(&self) -> u64 {
        self.state.lock().peak
    }
}

/// One turn; dropping it gives its units back.
pub struct Turn<'a> {
    turns: &'a Turns,
    units: u64,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.turns.state.lock().used -= self.units;
        self.turns.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const LONG: Duration = Duration::from_secs(60);

    fn until_waiting(t: &Turns, n: usize) {
        let end = Instant::now() + Duration::from_secs(30);
        while t.waiting() < n {
            assert!(Instant::now() < end, "{n} wait in line");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn what_runs_at_once_stays_within_the_cap_and_a_large_one_runs_alone() {
        let t = Turns::new(10, 4);
        let a = t.take(6, LONG);
        let b = t.take(4, LONG);
        assert!(a.is_some() && b.is_some());
        assert!(t.take(1, Duration::from_millis(20)).is_none(), "nothing is left");
        drop(a);
        assert!(t.take(6, LONG).is_some(), "given back");
        drop(b);
        let whole = t.take(u64::MAX, LONG);
        assert!(whole.is_some() && t.take(1, Duration::from_millis(20)).is_none(), "alone");
        assert_eq!(t.peak(), 10);
    }

    #[test]
    fn the_line_is_first_come_first_served_and_only_so_long() {
        let t = Arc::new(Turns::new(10, 3));
        let first = t.take(8, LONG);
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut all = Vec::new();
        // The large one comes first; the small ones would fit beside `first`.
        for (n, units) in [9u64, 1, 1].into_iter().enumerate() {
            let (t2, order) = (t.clone(), order.clone());
            all.push(std::thread::spawn(move || {
                let turn = t2.take(units, LONG);
                order.lock().push(n);
                turn.is_some()
            }));
            until_waiting(&t, n + 1);
        }
        assert!(t.take(1, LONG).is_none(), "a full line answers at once");
        assert!(order.lock().is_empty(), "nobody passes the large one");
        drop(first);
        assert!(all.into_iter().all(|w| w.join().expect("a caller")), "everybody gets a turn");
        assert_eq!(order.lock()[0], 0, "the large one first");
        assert_eq!(t.waiting(), 0);
    }

    #[test]
    fn one_that_gives_up_leaves_the_line_to_the_next() {
        let t = Arc::new(Turns::new(10, 4));
        let held = t.take(8, LONG);
        let t2 = t.clone();
        let large = std::thread::spawn(move || t2.take(9, Duration::from_millis(300)).is_some());
        until_waiting(&t, 1);
        let small = t.take(2, LONG);
        assert!(small.is_some(), "the small one gets in once the large one gave up");
        assert!(!large.join().expect("the large one"));
        drop(held);
    }
}
