//! The vault's open retry in a daemon that has just taken over.
//!
//! The root helper gives the vault's key to its unit's main process only, and
//! systemd may name the new daemon a little later. The first open fails then,
//! and the next try would come after a minute, or eight. So, while such a
//! daemon waits, its wait ends as soon as systemd names it. The one retry
//! thread does that: nobody opens beside it, except a person who asks to.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often systemd is asked.
const EVERY: Duration = Duration::from_secs(1);
/// The daemon before this one is gone by then (it drains for ten minutes at
/// most). After it, only the retry's own times count.
const FOR: Duration = Duration::from_secs(660);
/// How long the first agent start waits for the vault, at most.
pub const START_WAITS: Duration = Duration::from_secs(5);

/// The retry's waits.
pub struct Waits {
    /// How much longer systemd is asked; `None`: not (any more).
    ask_for: Option<Duration>,
}

impl Waits {
    /// This daemon's: systemd is asked only after a hand-off in a unit.
    pub fn here() -> Self {
        Self::new(crate::handoff::is_successor() && crate::handoff::under_systemd())
    }

    fn new(took_over: bool) -> Self {
        Waits { ask_for: took_over.then_some(FOR) }
    }

    /// Wait `d`, or until `named` (once: a failure after that is another one,
    /// and backs off as at any start).
    pub fn wait(&mut self, d: Duration, named: impl Fn() -> bool, mut nap: impl FnMut(Duration)) {
        let mut left = d;
        while let Some(ask_for) = self.ask_for.filter(|a| !a.is_zero()) {
            if named() {
                self.ask_for = None;
                return;
            }
            if left.is_zero() {
                return;
            }
            let n = left.min(EVERY);
            nap(n);
            left -= n;
            self.ask_for = Some(ask_for.saturating_sub(n));
        }
        nap(left);
    }
}

/// A late open is due: from before the first retry until the vault is served
/// AND what comes with it stands (known values are redacted, the tunnel and
/// the proxy have theirs), or until nobody tries any more.
static DUE: AtomicBool = AtomicBool::new(false);

/// Held by the one retry thread; however that ends, nothing is due after it.
pub struct Due(());

impl Due {
    pub fn now() -> Self {
        DUE.store(true, Ordering::SeqCst);
        Due(())
    }

    /// Open, then `publish`; due until both are done.
    pub fn until<T>(self, open: impl FnOnce() -> Option<T>, publish: impl FnOnce(T)) {
        if let Some(v) = open() {
            publish(v);
        }
    }
}

impl Drop for Due {
    fn drop(&mut self) {
        DUE.store(false, Ordering::SeqCst);
    }
}

/// Before the first agent starts after a hand-off: allow a brief wait for late
/// vault setup (redaction, secret references, tunnel, and proxy) to complete.
/// Never longer than [`START_WAITS`], whatever the root helper does, and not at
/// all where no late open is due.
pub fn give_it_a_moment() {
    if !moment(|| DUE.load(Ordering::SeqCst), std::thread::sleep) {
        k2_core::log_debug!("[vault] agents start before the vault is open; it goes on trying");
    }
}

/// True: nothing to wait for (any more).
fn moment(trying: impl Fn() -> bool, mut nap: impl FnMut(Duration)) -> bool {
    let step = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    while trying() {
        if waited >= START_WAITS {
            return false;
        }
        nap(step);
        waited += step;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// The retry's waits with a clock of the test's own: when each ended.
    fn ends(took_over: bool, named_at: u64, waits: &[u64]) -> Vec<u64> {
        let now = Cell::new(0);
        let mut w = Waits::new(took_over);
        waits
            .iter()
            .map(|d| {
                w.wait(Duration::from_secs(*d), || now.get() >= named_at, |n| now.set(now.get() + n.as_secs()));
                now.get()
            })
            .collect()
    }

    /// systemd names the daemon just after a failed try: the next try comes
    /// at once, not after the two minutes it would be. Once: what fails after
    /// that backs off as ever.
    #[test]
    fn the_vault_is_tried_as_soon_as_systemd_names_the_daemon() {
        assert_eq!(ends(true, 61, &[60, 120, 240]), [60, 61, 301]);
        assert_eq!(ends(true, 0, &[60, 120]), [0, 120], "named before the first wait");
        assert_eq!(ends(true, u64::MAX, &[60, 120, 240, 480]), [60, 180, 420, 900], "never named: the retry's own times");
        assert_eq!(ends(false, 0, &[60, 120]), [60, 180], "a plain start asks nothing");
        // Not asked for ever.
        let asked = Cell::new(0);
        let mut w = Waits::new(true);
        for _ in 0..4 {
            w.wait(
                Duration::from_secs(1800),
                || {
                    asked.set(asked.get() + 1);
                    false
                },
                |_| {},
            );
        }
        assert_eq!(asked.get(), 660);
    }

    /// A root helper that hangs or refuses keeps no agent from starting.
    #[test]
    fn the_first_agent_start_waits_for_the_vault_only_a_moment() {
        let slept = RefCell::new(Duration::ZERO);
        let nap = |d| *slept.borrow_mut() += d;
        assert!(!moment(|| true, nap), "given up");
        assert_eq!(*slept.borrow(), START_WAITS);
        *slept.borrow_mut() = Duration::ZERO;
        assert!(moment(|| *slept.borrow() < Duration::from_millis(1500), nap));
        assert_eq!(*slept.borrow(), Duration::from_millis(1500), "no longer than it takes");
        *slept.borrow_mut() = Duration::ZERO;
        assert!(moment(|| false, nap));
        assert_eq!(*slept.borrow(), Duration::ZERO);
    }

    /// The first agent start doesn't stop waiting when the vault is open, but
    /// when all that comes with it stands; and nothing stays due when the
    /// thread gives up, dies or never starts.
    #[test]
    fn the_open_is_due_until_what_comes_with_it_stands() {
        let due = || DUE.load(Ordering::SeqCst);
        assert!(!due(), "a plain start waits for nothing");
        let seen = RefCell::new(Vec::new());
        let d = Due::now();
        assert!(due(), "before the thread has begun");
        d.until(
            || {
                seen.borrow_mut().push(("opening", due()));
                Some(7)
            },
            |v| seen.borrow_mut().push((if v == 7 { "its steps" } else { "?" }, due())),
        );
        assert_eq!(*seen.borrow(), [("opening", true), ("its steps", true)]);
        assert!(!due());
        Due::now().until(|| None::<()>, |()| panic!("nothing opened"));
        assert!(!due(), "given up");
        assert!(std::panic::catch_unwind(|| Due::now().until(|| Some(()), |()| panic!("a step"))).is_err());
        assert!(!due(), "it died");
        drop(Due::now());
        assert!(!due(), "it never started");
        // The late steps end inside what is waited for.
        let vault = include_str!("mod.rs");
        let f = &vault[vault.find("fn publish_late(").expect("publish_late")..];
        let f = &f[..f.find("\n}\n").expect("its end")];
        assert!(f.find("ONE.lock()").expect("one at a time") < f.find("on_late_open(&v);").expect("its steps"));
        assert!(vault.contains("due.until(open, publish_late);"));
    }

    /// Where the two are used: the one retry thread, and before the door.
    #[test]
    fn the_retry_waits_like_that_and_the_door_opens_after_it() {
        let retry = include_str!("mod.rs");
        let f = &retry[retry.find("fn spawn_open_retry(").expect("the retry")..];
        assert!(f[..f.find("\n}\n").expect("its end")].contains("|d| waits.wait(d, crate::handoff::is_main_process, std::thread::sleep)"));
        let door = include_str!("../agent_isolation_not_yet.rs");
        let f = &door[door.find("    fn open(&self) {\n        crate::").expect("the door")..];
        let (vault, open) = (f.find("vault::after_hand_off::give_it_a_moment();"), f.find("set_not_yet(None)"));
        assert!(vault.expect("the vault's moment") < open.expect("open"));
    }
}
