//! The per-command waiter (S4a): a sender's call waits here, never
//! polling the database. The sinks [`bump`] a command's key when it moves
//! (an ack, `turn_started`, a failed turn, a death, a settle of the
//! daemon's own); a waiting call wakes, reads the row once, and decides.
//!
//! **Who tells the sender.** While a call is attached to a command it owns
//! what that command's final state asks (its answer says failed, or it types
//! a raw refusal into the raw CLI); the sinks' worker leaves it alone
//! ([`attached`]). A call that returns held detaches, and from then the
//! worker owns every later move (a late failure). [`Ticket::finish`] reads
//! the state, marks the sinks told and detaches under the board's lock, and
//! the worker checks [`attached`] under the same lock, so no move is told
//! twice and none is lost.
//!
//! Lock order: the board, then the database; nothing takes them the other
//! way round (the sinks only [`bump`], with no store guard held).

use std::collections::{HashMap, HashSet};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A command's key: by delivery id where it has one, else by number (the
/// interrupt).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Delivery { session_id: String, delivery_id: String },
    Seq { session_id: String, seq: u64 },
}

impl Key {
    fn session(&self) -> &str {
        match self {
            Key::Delivery { session_id, .. } | Key::Seq { session_id, .. } => session_id,
        }
    }
}

#[derive(Default)]
struct Board {
    /// Moves seen per key.
    gens: HashMap<Key, u64>,
    /// Moves seen per session (a death or a stall wakes every waiter on it).
    sessions: HashMap<String, u64>,
    /// Calls attached per key.
    attached: HashMap<Key, usize>,
    /// Commands the sinks' worker is telling now.
    worker: HashSet<Key>,
}

static BOARD: LazyLock<(Mutex<Board>, Condvar)> = LazyLock::new(|| (Mutex::new(Board::default()), Condvar::new()));

fn board() -> MutexGuard<'static, Board> {
    BOARD.0.lock().unwrap_or_else(|e| e.into_inner())
}

/// A command moved: wake the calls waiting on it.
pub(crate) fn bump(key: &Key) {
    let mut b = board();
    *b.gens.entry(key.clone()).or_default() += 1;
    if b.attached.get(key).copied().unwrap_or(0) == 0 {
        // Nobody waits: keep the map small.
        b.gens.remove(key);
    }
    drop(b);
    BOARD.1.notify_all();
}

/// Something happened to the whole session (it died, it stalled): wake
/// every call waiting on one of its commands.
pub(crate) fn bump_session(session_id: &str) {
    let mut b = board();
    let any = b.attached.keys().any(|k| k.session() == session_id);
    if any {
        *b.sessions.entry(session_id.to_owned()).or_default() += 1;
    } else {
        b.sessions.remove(session_id);
    }
    drop(b);
    BOARD.1.notify_all();
}

/// The worker's claim on telling command `key`: under the
/// board's one lock, granted only when no call is attached, the worker
/// isn't already on it, and `untold()` (a read of the row's mark) says it
/// still needs telling. A call's [`Ticket::finish`] decides under the same
/// lock, so exactly one of them tells. Release with [`worker_release`].
pub(crate) fn worker_claim(key: &Key, untold: impl FnOnce() -> bool) -> bool {
    let mut b = board();
    if b.attached.get(key).copied().unwrap_or(0) > 0 || b.worker.contains(key) || !untold() {
        return false;
    }
    b.worker.insert(key.clone());
    true
}

/// The worker is done telling `key`.
pub(crate) fn worker_release(key: &Key) {
    board().worker.remove(key);
}

/// One call's hold on a command, made **before** the command is queued so
/// no move is missed.
pub(crate) struct Ticket {
    key: Key,
    gen: u64,
    session_gen: u64,
    done: bool,
}

impl Ticket {
    pub(crate) fn attach(key: Key) -> Ticket {
        let mut b = board();
        *b.attached.entry(key.clone()).or_default() += 1;
        let gen = b.gens.get(&key).copied().unwrap_or(0);
        let session_gen = b.sessions.get(key.session()).copied().unwrap_or(0);
        Ticket { key, gen, session_gen, done: false }
    }

    /// The key, now known (the interrupt's number comes from the queueing).
    pub(crate) fn rekey(&mut self, key: Key) {
        let mut b = board();
        detach(&mut b, &self.key);
        *b.attached.entry(key.clone()).or_default() += 1;
        self.gen = b.gens.get(&key).copied().unwrap_or(0);
        self.session_gen = b.sessions.get(key.session()).copied().unwrap_or(0);
        self.key = key;
    }

    /// Wait until the command moves (or its session does), or `deadline`.
    /// True when something moved. A spurious wake re-checks the counters.
    pub(crate) fn wait_change(&mut self, deadline: Instant) -> bool {
        let mut b = board();
        loop {
            let g = b.gens.get(&self.key).copied().unwrap_or(0);
            let s = b.sessions.get(self.key.session()).copied().unwrap_or(0);
            if g != self.gen || s != self.session_gen {
                self.gen = g;
                self.session_gen = s;
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = BOARD.1.wait_timeout(b, deadline - now).unwrap_or_else(|e| e.into_inner());
            b = next;
        }
    }

    /// Decide under the board's lock and detach: `f` reads the row (and
    /// marks the sinks told for a state this call answers), so the worker
    /// either sees this call attached (and leaves it) or sees it gone with
    /// its mark set. `f` is told whether the worker is telling this command
    /// now (then the call answers its caller but tells nothing itself).
    pub(crate) fn finish<R>(mut self, f: impl FnOnce(bool) -> R) -> R {
        let mut b = board();
        let busy = b.worker.contains(&self.key);
        let out = f(busy);
        detach(&mut b, &self.key);
        self.done = true;
        out
    }
}

fn detach(b: &mut Board, key: &Key) {
    if let Some(n) = b.attached.get_mut(key) {
        *n = n.saturating_sub(1);
        if *n == 0 {
            b.attached.remove(key);
            b.gens.remove(key);
        }
    }
    let session = key.session().to_owned();
    if !b.attached.keys().any(|k| k.session() == session) {
        b.sessions.remove(&session);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.done {
            let mut b = board();
            detach(&mut b, &self.key);
        }
    }
}

/// The caller's wait, as a deadline.
pub(crate) fn deadline(wait: Duration) -> Instant {
    Instant::now() + wait
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Is a call attached to `key`? Read under the board's lock (the
    /// worker's claim reads the same count, [`worker_claim`]).
    fn attached(key: &Key) -> bool {
        board().attached.get(key).copied().unwrap_or(0) > 0
    }

    fn key(n: u64) -> Key {
        Key::Seq { session_id: format!("s-w{n}"), seq: n }
    }

    #[test]
    fn a_bump_wakes_its_waiter_and_only_its_own() {
        let mut t = Ticket::attach(key(1));
        let mut other = Ticket::attach(key(2));
        assert!(attached(&key(1)));
        let k = key(1);
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            bump(&k);
        });
        assert!(t.wait_change(deadline(Duration::from_secs(5))), "woken by its bump");
        h.join().unwrap();
        assert!(!other.wait_change(deadline(Duration::from_millis(50))), "another key is not woken");
        t.finish(|_| ());
        assert!(!attached(&key(1)), "detached by finish");
        drop(other);
        assert!(!attached(&key(2)), "detached by drop");
    }

    #[test]
    fn a_session_bump_wakes_every_waiter_on_it_and_a_bump_before_attach_is_not_seen() {
        bump(&key(3));
        let mut t = Ticket::attach(key(3));
        assert!(!t.wait_change(deadline(Duration::from_millis(30))), "the earlier bump is not a move for this call");
        bump_session("s-w3");
        assert!(t.wait_change(deadline(Duration::from_millis(30))));
        let mut t2 = Ticket::attach(Key::Delivery { session_id: "s-w9".into(), delivery_id: "d".into() });
        t2.rekey(Key::Seq { session_id: "s-w9".into(), seq: 4 });
        bump(&Key::Seq { session_id: "s-w9".into(), seq: 4 });
        assert!(t2.wait_change(deadline(Duration::from_millis(30))), "the new key is watched");
    }
}

#[cfg(test)]
mod claim_tests {
    use super::*;

    /// The worker can't claim a command a call is attached to,
    /// nor one already told, nor claim it twice; a call finishing while the
    /// worker holds it is told so.
    #[test]
    fn exactly_one_of_the_call_and_the_worker_tells() {
        let k = Key::Seq { session_id: "s-claim".into(), seq: 1 };
        let t = Ticket::attach(k.clone());
        assert!(!worker_claim(&k, || true), "a call is attached");
        t.finish(|busy| assert!(!busy));
        assert!(!worker_claim(&k, || false), "told already");
        assert!(worker_claim(&k, || true));
        assert!(!worker_claim(&k, || true), "once");
        let t2 = Ticket::attach(k.clone());
        t2.finish(|busy| assert!(busy, "a repeat call while the worker tells: it tells nothing"));
        worker_release(&k);
        assert!(worker_claim(&k, || true));
        worker_release(&k);
    }
}
