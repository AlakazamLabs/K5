//! The write locks' liveness and bounds under random load, and a holder that unwinds
//! (`fair.rs`).
//!
//! - `the_locks_stay_live_and_bounded_under_random_load`: per seed, 16 slots in which
//!   participants come and go (each a new thread, in a random lane, for a random number of
//!   calls), on 1 or 4 session locks over one store turn, with the tick in the prompt lane;
//!   random hold times, zero included; calls nested as an edit's are (a session lock, then the
//!   store turn inside it), on one lock alone, or on every session lock at once, asked for ahead and
//!   got or given up. A watchdog fails the run (it stops the process)
//!   when no call completes for 30,000 polls of 1 ms; every call completes, each lock is held by
//!   one call at a time, prompt calls are overtaken by at most one agent call and agent calls by
//!   at most the bound (1, 4 or 128 by seed). Seeds: `MPC_FAIR_STRESS_SEEDS` (default 6),
//!   from `MPC_FAIR_STRESS_FROM` (default 0).
//! - `a_due_agent_is_not_passed_by_a_later_agent_after_its_lane_was_passed_down`: forced, no
//!   clock: an agent call at the store turn whose wait was in a prompt lane passed down to it
//!   while people's calls went in, then back in the agents' lane, is overtaken by at most one
//!   later agent call (bound 1), whoever gets the agents' turn among people.
//! - `a_holder_unwinding_poisons_the_lock_as_std_does_and_leaves_the_queue_clear`: callers
//!   after a holder that unwinds are told the lock is poisoned, as with std's mutex, and none is
//!   left waiting, due or in the lane.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::fair::probe::{self, Lock};
use crate::fair::{held_for_tests, in_prompt_lane, FairMutex, Lane, Which};

/// A small deterministic generator (xorshift).
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// A watchdog on the calling thread: returns once `done` reaches `target`; when no call has
/// completed for 30,000 polls of 1 ms, prints `dump` and stops the process, so a lock that
/// stops letting calls in fails the row instead of hanging the run.
pub(crate) fn watch_progress(done: &AtomicU64, target: u64, dump: impl Fn() -> String) {
    const STILL_POLLS: u32 = 30_000;
    let (mut last, mut still) = (u64::MAX, 0u32);
    loop {
        let now = done.load(Ordering::SeqCst);
        if now >= target {
            return;
        }
        if now == last {
            still += 1;
            if still >= STILL_POLLS {
                eprintln!(
                    "row: no call completed in {STILL_POLLS} polls ({now} of {target} done): {}",
                    dump()
                );
                std::process::abort();
            }
        } else {
            (last, still) = (now, 0);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Hold a lock for a random while: no time at all, a few spins, or a long spin with a yield.
fn hold(r: &mut Rng) {
    match r.below(4) {
        0 => {}
        1 => (0..r.below(64)).for_each(|_| std::hint::spin_loop()),
        2 => (0..r.below(4_000)).for_each(|_| std::hint::spin_loop()),
        _ => std::thread::yield_now(),
    }
}

/// One seed's locks: the session locks, the store turn, and a flag per lock that a holder
/// sets while inside (each lock is held by one call at a time).
struct Locks {
    sessions: Vec<FairMutex<u64>>,
    store: FairMutex<u64>,
    inside: Vec<AtomicBool>,
    bound: u32,
    /// One call at a time asks for every session lock.
    all: Mutex<()>,
    /// Lock-free reports of what went wrong (asserted after the run).
    bad: Mutex<Vec<String>>,
}

impl Locks {
    fn report(&self, what: String) {
        let mut b = self.bad.lock().unwrap();
        if b.len() < 20 {
            b.push(what);
        }
    }

    /// Hold lock `i` (a session lock, or `sessions.len()` for the store) as one call does.
    fn enter(&self, i: usize) {
        if self.inside[i].swap(true, Ordering::SeqCst) {
            self.report(format!("lock {i} held by two calls at once"));
        }
    }

    fn leave(&self, i: usize) {
        self.inside[i].store(false, Ordering::SeqCst);
    }

    /// One call: a session lock with the store turn inside it (as an edit), a session lock
    /// alone, or the store turn alone; each checked for its overtakes after.
    fn call(&self, r: &mut Rng, lane: Lane) {
        let store_i = self.sessions.len();
        probe::take(Lock::Session);
        probe::take(Lock::Store);
        let d = r.below(self.sessions.len() as u64) as usize;
        match r.below(11) {
            0..=6 => {
                let mut g = self.sessions[d].lock_in(lane).ok().expect("not poisoned");
                self.enter(d);
                *g += 1;
                hold(r);
                {
                    let mut s = self.store.lock().ok().expect("not poisoned");
                    self.enter(store_i);
                    *s += 1;
                    hold(r);
                    self.leave(store_i);
                }
                hold(r);
                self.leave(d);
            }
            7 | 8 => {
                let mut g = self.sessions[d].lock_in(lane).ok().expect("not poisoned");
                self.enter(d);
                *g += 1;
                hold(r);
                self.leave(d);
            }
            // every session lock at once, asked for ahead (one such call at a time, as the pool's
            // lock has it), with time to get them or with none: then it leaves the queues
            10 => {
                let _one = self.all.lock().unwrap();
                let wait = Duration::from_secs(60) * u32::from(r.below(2) == 0);
                let end = Instant::now() + wait;
                let asked: Vec<_> = self.sessions.iter().map(FairMutex::announce).collect();
                in_prompt_lane(|| {
                    let mut held = Vec::new();
                    for (i, a) in asked.into_iter().enumerate() {
                        let Some(g) = a.until(end) else { break };
                        let mut g = g.ok().expect("not poisoned");
                        self.enter(i);
                        *g += 1;
                        held.push(g);
                    }
                    hold(r);
                    (0..held.len()).for_each(|i| self.leave(i));
                });
            }
            _ => {
                let mut s = self.store.lock_in(lane).ok().expect("not poisoned");
                self.enter(store_i);
                *s += 1;
                hold(r);
                self.leave(store_i);
            }
        }
        let (sw, _) = probe::take(Lock::Session);
        let (gw, _) = probe::take(Lock::Store);
        let prompt = lane == Lane::Prompt || crate::fair::current_lane() == Lane::Prompt;
        let max = if prompt { 1 } else { u64::from(self.bound) };
        if sw > max || gw > max {
            self.report(format!(
                "a {} call was overtaken by agent calls {sw} times at a session lock and {gw} at \
                 the store (bound {max})",
                if prompt { "prompt" } else { "agent" }
            ));
        }
    }
}

/// One seed of the stress row: what it saw.
fn stress(seed: u64) -> String {
    const SLOTS: usize = 16;
    const CALLS: u64 = 12_000;
    let mut rng = Rng::new(seed);
    let docs = [1usize, 4][(seed % 2) as usize];
    let bound = [1u32, 4, 128][((seed / 2) % 3) as usize];
    let locks = Locks {
        sessions: (0..docs)
            .map(|_| FairMutex::with_bound(0, Which::Session, bound))
            .collect(),
        store: FairMutex::with_bound(0, Which::Store, bound),
        inside: (0..=docs).map(|_| AtomicBool::new(false)).collect(),
        bound,
        all: Mutex::new(()),
        bad: Mutex::new(Vec::new()),
    };
    let claimed = AtomicU64::new(0);
    let done = AtomicU64::new(0);
    let finished = AtomicBool::new(false);
    let joins = AtomicU64::new(0);
    let ticks = AtomicU64::new(0);
    std::thread::scope(|sc| {
        for _ in 0..SLOTS {
            let slot_seed = rng.next();
            let (locks, claimed, done, joins) = (&locks, &claimed, &done, &joins);
            sc.spawn(move || {
                let mut r = Rng::new(slot_seed);
                while claimed.load(Ordering::SeqCst) < CALLS {
                    // a participant joins: a thread of its own, a lane, a life of some calls
                    let life = 1 + r.below(200);
                    let lane = if r.below(4) == 0 {
                        Lane::Prompt
                    } else {
                        Lane::Agent
                    };
                    let mut pr = Rng::new(r.next());
                    joins.fetch_add(1, Ordering::SeqCst);
                    std::thread::scope(|inner| {
                        inner.spawn(move || {
                            for _ in 0..life {
                                if claimed.fetch_add(1, Ordering::SeqCst) >= CALLS {
                                    break;
                                }
                                locks.call(&mut pr, lane);
                                done.fetch_add(1, Ordering::SeqCst);
                            }
                            // it leaves holding nothing, back in the agents' lane
                            if held_for_tests() != 0 || crate::fair::current_lane() != Lane::Agent {
                                locks.report("a participant left with a lane or a lock".into());
                            }
                        });
                    });
                }
            });
        }
        {
            let (locks, finished, ticks) = (&locks, &finished, &ticks);
            let mut r = Rng::new(rng.next());
            sc.spawn(move || {
                in_prompt_lane(|| {
                    while !finished.load(Ordering::SeqCst) {
                        locks.call(&mut r, Lane::Agent);
                        ticks.fetch_add(1, Ordering::SeqCst);
                    }
                })
            });
        }
        watch_progress(&done, CALLS, || {
            let mut out: Vec<String> = locks
                .sessions
                .iter()
                .map(|s| format!("session {:?}", s.snapshot()))
                .collect();
            out.push(format!("store {:?}", locks.store.snapshot()));
            out.join("; ")
        });
        finished.store(true, Ordering::SeqCst);
    });
    let bad = locks.bad.into_inner().unwrap();
    assert!(
        bad.is_empty(),
        "row: seed {seed} (docs {docs}, bound {bound}): {bad:?}"
    );
    let clear = (false, 0, false, false, 0);
    for (i, s) in locks.sessions.iter().enumerate() {
        assert_eq!(
            s.snapshot(),
            clear,
            "row: seed {seed}: session lock {i} left with a holder, waiters or a hand-off"
        );
    }
    assert_eq!(
        locks.store.snapshot(),
        clear,
        "row: seed {seed}: the store turn left with a holder, waiters or a hand-off"
    );
    let calls: u64 = locks
        .sessions
        .iter()
        .map(|s| *s.lock().ok().expect("not poisoned"))
        .sum::<u64>()
        + *locks.store.lock().ok().expect("not poisoned");
    assert!(
        calls >= CALLS,
        "control: seed {seed}: every call held its locks ({calls} lock holds for {CALLS} calls)"
    );
    format!(
        "seed {seed} docs {docs} bound {bound}: {} calls, {} participants, {} tick calls, {calls} \
         lock holds",
        done.load(Ordering::SeqCst),
        joins.load(Ordering::SeqCst),
        ticks.load(Ordering::SeqCst)
    )
}

/// Many seeds of random load: every call completes, each lock is held by one call at a time,
/// and the bounds hold; the locks end clear.
#[test]
fn the_locks_stay_live_and_bounded_under_random_load() {
    let var = |k: &str, d: u64| crate::differential::setting(k, d);
    let (from, seeds) = (
        var("MPC_FAIR_STRESS_FROM", 0),
        crate::differential::runs("MPC_FAIR_STRESS_SEEDS", 6),
    );
    for seed in from..from + seeds {
        eprintln!("STRESS {}", stress(seed));
    }
    eprintln!("STRESS done: {seeds} seeds from {from}");
}

/// A holder that unwinds while three agent calls and a prompt call wait: each waiter is told
/// the lock is poisoned, exactly as std's mutex tells its waiters, none is left waiting, due or
/// in the lane, and later callers in either lane are told at once.
#[test]
fn a_holder_unwinding_poisons_the_lock_as_std_does_and_leaves_the_queue_clear() {
    for prompt_at in 0..4 {
        let m = FairMutex::with_bound(0u64, Which::Session, 1);
        let s = std::sync::Mutex::new(0u64);
        let (m, s) = (&m, &s);
        let lanes: Vec<Lane> = (0..4)
            .map(|i| {
                if i == prompt_at {
                    Lane::Prompt
                } else {
                    Lane::Agent
                }
            })
            .collect();
        std::thread::scope(|sc| {
            let (held_tx, held_rx) = mpsc::channel();
            let (go_tx, go_rx) = mpsc::channel::<()>();
            let holder = sc.spawn(move || {
                let _g = m.lock_in(Lane::Agent).ok().expect("free");
                let _s = s.lock().unwrap();
                held_tx.send(()).unwrap();
                go_rx.recv().unwrap();
                panic!("the holder unwinds");
            });
            held_rx.recv().unwrap();
            let waiters: Vec<_> = lanes
                .iter()
                .map(|&lane| sc.spawn(move || (m.lock_in(lane).is_err(), s.lock().is_err())))
                .collect();
            let queued = AtomicU64::new(0);
            let target = lanes.len() as u64;
            // the waiters are queued before the holder goes
            std::thread::scope(|w| {
                w.spawn(|| {
                    while m.snapshot().1 < lanes.len() {
                        std::thread::yield_now();
                    }
                    queued.store(target, Ordering::SeqCst);
                });
                watch_progress(&queued, target, || format!("{:?}", m.snapshot()));
            });
            go_tx.send(()).unwrap();
            assert!(holder.join().is_err(), "control: the holder unwound");
            for (i, w) in waiters.into_iter().enumerate() {
                let (fair, std) = w.join().expect("a waiter returns");
                assert!(std, "control: std's mutex told waiter {i} it is poisoned");
                assert_eq!(
                    fair, std,
                    "row: waiter {i} (prompt at {prompt_at}) is told what std's mutex tells it"
                );
            }
        });
        let clear = (false, 0, false, false, 0);
        assert_eq!(
            m.snapshot(),
            clear,
            "row: after the waiters, the queue is clear (prompt at {prompt_at})"
        );
        assert!(
            m.lock_in(Lane::Prompt).is_err() && m.lock_in(Lane::Agent).is_err(),
            "row: later callers in either lane are told the lock is poisoned"
        );
        assert_eq!(m.snapshot(), clear, "row: and the queue stays clear");
    }
}

/// A thread of the row's own: `ats` armed at the store's writer turn first, then `f`.
fn on_thread<'scope, T: Send + 'scope>(
    sc: &'scope std::thread::Scope<'scope, '_>,
    ats: &[probe::At],
    f: impl FnOnce() -> T + Send + 'scope,
) -> (
    Vec<Arc<probe::Stop>>,
    std::thread::ScopedJoinHandle<'scope, T>,
) {
    let (tx, rx) = mpsc::channel();
    let ats = ats.to_vec();
    let h = sc.spawn(move || {
        let stops: Vec<_> = ats
            .into_iter()
            .map(|at| probe::stop_at(Lock::Store, at))
            .collect();
        tx.send(stops).expect("the row waits for the stops");
        f()
    });
    (rx.recv().expect("the thread armed its stops"), h)
}

/// One call at the store's writer turn in `lane`: the most times it was overtaken by agent calls.
fn store_call(store: &FairMutex<u64>, lane: Lane) -> u64 {
    probe::take(Lock::Store);
    *store.lock_in(lane).ok().expect("not poisoned") += 1;
    probe::take(Lock::Store).0
}

/// Forced, timing-free (`fair::probe`'s stops and the queue's own state, never a clock), at a
/// store turn of bound 1, with k the people's bound in effect: an agent holds the turn; k
/// people's calls queue; agent A, holding a doc's session lock, queues behind them; a prompt
/// call asks ahead for that doc, so A's wait at the store is in the prompt lane passed down to it
/// while the k people's calls go in; agent X queues after the first of them went in (it waits
/// through the other k - 1). The prompt call gives up: A is in the agents' lane again, having
/// waited through all k people's calls. If the lock is free then, a later agent Y takes it (A's
/// one overtake: A is due), a person's call Q goes in, and X has waited through k people's
/// calls: a lock that counts A's people's calls only while A was in the agents' lane gives the
/// agents' turn among people to X, a second later agent call let in ahead of A. A is overtaken
/// by agent calls at most once.
#[test]
fn a_due_agent_is_not_passed_by_a_later_agent_after_its_lane_was_passed_down() {
    use probe::{At, Seen};
    let k = crate::fair::people_max_for_tests();
    assert!(
        (2..=256).contains(&k),
        "control: the people's bound in effect is {k}"
    );
    let store = FairMutex::with_bound(0u64, Which::Store, 1);
    let doc = FairMutex::with_bound(0u64, Which::Session, 1);
    let (store, doc) = (&store, &doc);
    let (worst, waited, free) = std::thread::scope(|sc| {
        let (h, h_t) = on_thread(sc, &[At::Holding], move || store_call(store, Lane::Agent));
        assert_eq!(
            h[0].seen(),
            Seen::Stopped,
            "control: an agent holds the turn"
        );
        // k people's calls queue; the first and the last stop holding the turn
        let (mut people, mut people_t) = (Vec::new(), Vec::new());
        for i in 0..k {
            let ats: &[At] = if i == 0 || i + 1 == k {
                &[At::Queued, At::Holding]
            } else {
                &[At::Queued]
            };
            let (s, t) = on_thread(sc, ats, move || store_call(store, Lane::Prompt));
            assert_eq!(s[0].seen(), Seen::Stopped, "control: person {i} queued");
            people.push(s);
            people_t.push(t);
        }
        let (a, a_t) = on_thread(sc, &[At::Waiting], move || {
            let g = doc.lock_in(Lane::Agent).ok().expect("not poisoned");
            let n = store_call(store, Lane::Agent);
            let waited = crate::fair::last_wait_for_tests();
            drop(g);
            (n, waited)
        });
        assert_eq!(
            a[0].seen(),
            Seen::Stopped,
            "control: A waits at the turn, holding the doc's session lock"
        );
        let asked = doc.announce();
        assert_eq!(
            doc.snapshot().4,
            1,
            "control: a prompt call waits for the doc A holds"
        );
        h[0].release();
        h_t.join().expect("the holder");
        assert_eq!(
            people[0][1].seen(),
            Seen::Stopped,
            "control: the first person's call holds the turn"
        );
        let (x, x_t) = on_thread(sc, &[At::Waiting], move || store_call(store, Lane::Agent));
        assert_eq!(x[0].seen(), Seen::Stopped, "control: X waits at the turn");
        people[0][1].release();
        let last = people.last().expect("k >= 2");
        assert_eq!(
            last[1].seen(),
            Seen::Stopped,
            "control: the last person's call holds the turn"
        );
        drop(asked);
        assert_eq!(doc.snapshot().4, 0, "control: the prompt call gave up");
        last[1].release();
        people_t
            .pop()
            .expect("k >= 2")
            .join()
            .expect("the last person's call");
        // decided by the lock alone: every other call is stopped or done
        let free = !store.snapshot().0;
        if free {
            let (y, y_t) = on_thread(sc, &[At::Holding], move || store_call(store, Lane::Agent));
            assert_eq!(y[0].seen(), Seen::Stopped, "control: Y holds the turn");
            let (q, q_t) = on_thread(sc, &[At::Queued], move || store_call(store, Lane::Prompt));
            assert_eq!(q[0].seen(), Seen::Stopped, "control: Q queued");
            y[0].release();
            y_t.join().expect("Y");
            q_t.join().expect("Q");
        }
        x[0].release();
        a[0].release();
        x_t.join().expect("X");
        for t in people_t {
            t.join().expect("a person's call");
        }
        let (worst, waited) = a_t.join().expect("A");
        (worst, waited, free)
    });
    eprintln!(
        "PASSED-DOWN: after the {k} people's calls the turn was {}; A waited through {waited} \
         calls and was overtaken by {worst} agent calls (bound 1)",
        if free { "free" } else { "handed on" }
    );
    assert!(
        waited >= u64::from(k),
        "control: A waited through the {k} people's calls ({waited} calls)"
    );
    assert!(
        worst <= 1,
        "row: an agent call whose wait was in a passed-down prompt lane for a while was \
         overtaken {worst} times by later agent calls (bound 1)"
    );
}
